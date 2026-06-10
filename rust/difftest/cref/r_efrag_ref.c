// Frozen verbatim copy of the live r_efrag.c cores (R_RemoveEfrags,
// R_SplitEntityOnNode, R_AddEfrags) for the differential harness, compared
// against quakecore::r_efrag on the full final linkage (leaf chains, entity
// chains, free list, topnode). The only adaptations: the globals the
// originals used (r_addent, r_emins/r_emaxs, r_pefragtopnode, lastlink,
// cl.free_efrags, cl_entities, cl.worldmodel->nodes) are passed as
// parameters, and Con_Printf("Too many efrags!\n") is lifted to an
// on_exhausted callback so the harness can count overflow events; every
// statement is otherwise unchanged. R_SplitEntityOnNode2 and R_StoreEfrags
// are dead in the compiled set (their consumers died with the software
// rasterizer) and are not frozen here.

#include "quakedef.h"

void Ref_R_RemoveEfrags(entity_t *ent, efrag_t **free_efrags) {
  efrag_t *ef, *old, *walk, **prev;

  ef = ent->efrag;

  while (ef) {
    prev = &ef->leaf->efrags;
    while (1) {
      walk = *prev;
      if (!walk)
        break;
      if (walk == ef) { // remove this fragment
        *prev = ef->leafnext;
        break;
      } else
        prev = &walk->leafnext;
    }

    old = ef;
    ef = ef->entnext;

    // put it on the free list
    old->entnext = *free_efrags;
    *free_efrags = old;
  }

  ent->efrag = NULL;
}

void Ref_R_SplitEntityOnNode(mnode_t *node, entity_t *r_addent,
                             vec3_t r_emins, vec3_t r_emaxs,
                             mnode_t **r_pefragtopnode, efrag_t ***lastlink,
                             efrag_t **free_efrags,
                             void (*on_exhausted)(void)) {
  efrag_t *ef;
  mplane_t *splitplane;
  mleaf_t *leaf;
  int sides;

  if (node->contents == CONTENTS_SOLID) {
    return;
  }

  // add an efrag if the node is a leaf

  if (node->contents < 0) {
    if (!*r_pefragtopnode)
      *r_pefragtopnode = node;

    leaf = (mleaf_t *)node;

    // grab an efrag off the free list
    ef = *free_efrags;
    if (!ef) {
      on_exhausted(); // Con_Printf ("Too many efrags!\n");
      return;         // no free fragments...
    }
    *free_efrags = (*free_efrags)->entnext;

    ef->entity = r_addent;

    // add the entity link
    **lastlink = ef;
    *lastlink = &ef->entnext;
    ef->entnext = NULL;

    // set the leaf links
    ef->leaf = leaf;
    ef->leafnext = leaf->efrags;
    leaf->efrags = ef;

    return;
  }

  // NODE_MIXED

  splitplane = node->plane;
  sides = BOX_ON_PLANE_SIDE(r_emins, r_emaxs, splitplane);

  if (sides == 3) {
    // split on this plane
    // if this is the first splitter of this bmodel, remember it
    if (!*r_pefragtopnode)
      *r_pefragtopnode = node;
  }

  // recurse down the contacted sides
  if (sides & 1)
    Ref_R_SplitEntityOnNode(node->children[0], r_addent, r_emins, r_emaxs,
                            r_pefragtopnode, lastlink, free_efrags,
                            on_exhausted);

  if (sides & 2)
    Ref_R_SplitEntityOnNode(node->children[1], r_addent, r_emins, r_emaxs,
                            r_pefragtopnode, lastlink, free_efrags,
                            on_exhausted);
}

void Ref_R_AddEfrags(entity_t *ent, entity_t *world_ent, mnode_t *world_nodes,
                     efrag_t **free_efrags, void (*on_exhausted)(void)) {
  model_t *entmodel;
  int i;
  entity_t *r_addent;
  efrag_t **lastlink;
  mnode_t *r_pefragtopnode;
  vec3_t r_emins, r_emaxs;

  if (!ent->model)
    return;

  if (ent == world_ent)
    return; // never add the world

  r_addent = ent;

  lastlink = &ent->efrag;
  r_pefragtopnode = NULL;

  entmodel = ent->model;

  for (i = 0; i < 3; i++) {
    r_emins[i] = ent->origin[i] + entmodel->mins[i];
    r_emaxs[i] = ent->origin[i] + entmodel->maxs[i];
  }

  Ref_R_SplitEntityOnNode(world_nodes, r_addent, r_emins, r_emaxs,
                          &r_pefragtopnode, &lastlink, free_efrags,
                          on_exhausted);

  ent->topnode = r_pefragtopnode;
}
