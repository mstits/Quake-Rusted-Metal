// Frozen C reference for view.c's view-feel math (V_CalcRoll / V_CalcBob),
// copied verbatim from src/core/view.c so quakecore::view can be diff-tested
// bit-for-bit. Minimal globals stand in for the cvar_t / client_state_t the
// originals read; mathlib.c (linked into the cref) provides AngleVectors.

#include <math.h>

typedef float vec3_t[3];
typedef struct { float value; } cvar_t;

#define DotProduct(x,y) ((x)[0]*(y)[0]+(x)[1]*(y)[1]+(x)[2]*(y)[2])

extern void AngleVectors(vec3_t angles, vec3_t forward, vec3_t right, vec3_t up);

typedef struct { int destcolor[3]; int percent; } cshift_t;
#define NUM_CSHIFTS 4
#define PITCH 0
#define YAW 1
#define ROLL 2

typedef struct { vec3_t origin; vec3_t angles; } entity_t;
#define STAT_HEALTH 0
#define CSHIFT_CONTENTS 0
#define CSHIFT_POWERUP 3
#define CONTENTS_EMPTY -1
#define CONTENTS_SOLID -2
#define CONTENTS_SLIME -4
#define CONTENTS_LAVA -5
#define IT_INVISIBILITY 524288
#define IT_INVULNERABILITY 1048576
#define IT_SUIT 2097152
#define IT_QUAD 4194304

static cshift_t cshift_empty = { {130,80,50}, 0 };
static cshift_t cshift_water = { {130,80,50}, 128 };
static cshift_t cshift_slime = { {0,25,5}, 150 };
static cshift_t cshift_lava = { {255,80,0}, 150 };

static vec3_t forward, right, up;
static cvar_t cl_rollangle, cl_rollspeed, cl_bob, cl_bobcycle, cl_bobup;
static cvar_t gl_cshiftpercent;
static cvar_t v_idlescale, v_iroll_cycle, v_iroll_level,
              v_ipitch_cycle, v_ipitch_level, v_iyaw_cycle, v_iyaw_level;
static cvar_t v_kicktime;
static float v_blend[4];
static float v_dmg_time, v_dmg_roll, v_dmg_pitch;
static double host_frametime;
static entity_t cl_entities[1];
static int noclip_anglehack;
static struct { int demoplayback; } cls;
static cvar_t cl_forwardspeed, v_centermove, v_centerspeed;
static struct { vec3_t viewangles; vec3_t vieworg; } r_refdef;
static struct {
	double time; vec3_t velocity; cshift_t cshifts[NUM_CSHIFTS];
	int viewentity; int stats[8]; int items;
	int onground; int nodrift; struct { float forwardmove; } cmd;
	float driftmove; float pitchvel; float idealpitch; vec3_t viewangles;
	double laststop;
} cl;

// ---- verbatim from src/core/view.c ----

float V_CalcRoll (vec3_t angles, vec3_t velocity)
{
	float	sign;
	float	side;
	float	value;

	AngleVectors (angles, forward, right, up);
	side = DotProduct (velocity, right);
	sign = side < 0 ? -1 : 1;
	side = fabs(side);

	value = cl_rollangle.value;

	if (side < cl_rollspeed.value)
		side = side * value / cl_rollspeed.value;
	else
		side = value;

	return side*sign;
}

float V_CalcBob (void)
{
	float	bob;
	float	cycle;

	cycle = cl.time - (int)(cl.time/cl_bobcycle.value)*cl_bobcycle.value;
	cycle /= cl_bobcycle.value;
	if (cycle < cl_bobup.value)
		cycle = M_PI * cycle / cl_bobup.value;
	else
		cycle = M_PI + M_PI*(cycle-cl_bobup.value)/(1.0 - cl_bobup.value);

	bob = sqrt(cl.velocity[0]*cl.velocity[0] + cl.velocity[1]*cl.velocity[1]) * cl_bob.value;
	bob = bob*0.3 + bob*0.7*sin(cycle);
	if (bob > 4)
		bob = 4;
	else if (bob < -7)
		bob = -7;
	return bob;
}

void V_CalcBlend (void)
{
	float	r, g, b, a, a2;
	int		j;

	r = 0;
	g = 0;
	b = 0;
	a = 0;

	for (j=0 ; j<NUM_CSHIFTS ; j++)
	{
		if (!gl_cshiftpercent.value)
			continue;

		a2 = ((cl.cshifts[j].percent * gl_cshiftpercent.value) / 100.0) / 255.0;

		if (!a2)
			continue;
		a = a + a2*(1-a);
		a2 = a2/a;
		r = r*(1-a2) + cl.cshifts[j].destcolor[0]*a2;
		g = g*(1-a2) + cl.cshifts[j].destcolor[1]*a2;
		b = b*(1-a2) + cl.cshifts[j].destcolor[2]*a2;
	}

	v_blend[0] = r/255.0;
	v_blend[1] = g/255.0;
	v_blend[2] = b/255.0;
	v_blend[3] = a;
	if (v_blend[3] > 1)
		v_blend[3] = 1;
	if (v_blend[3] < 0)
		v_blend[3] = 0;
}

void V_AddIdle (void)
{
	r_refdef.viewangles[ROLL] += v_idlescale.value * sin(cl.time*v_iroll_cycle.value) * v_iroll_level.value;
	r_refdef.viewangles[PITCH] += v_idlescale.value * sin(cl.time*v_ipitch_cycle.value) * v_ipitch_level.value;
	r_refdef.viewangles[YAW] += v_idlescale.value * sin(cl.time*v_iyaw_cycle.value) * v_iyaw_level.value;
}

void V_BoundOffsets (void)
{
	entity_t	*ent;

	ent = &cl_entities[cl.viewentity];

	if (r_refdef.vieworg[0] < ent->origin[0] - 14)
		r_refdef.vieworg[0] = ent->origin[0] - 14;
	else if (r_refdef.vieworg[0] > ent->origin[0] + 14)
		r_refdef.vieworg[0] = ent->origin[0] + 14;
	if (r_refdef.vieworg[1] < ent->origin[1] - 14)
		r_refdef.vieworg[1] = ent->origin[1] - 14;
	else if (r_refdef.vieworg[1] > ent->origin[1] + 14)
		r_refdef.vieworg[1] = ent->origin[1] + 14;
	if (r_refdef.vieworg[2] < ent->origin[2] - 22)
		r_refdef.vieworg[2] = ent->origin[2] - 22;
	else if (r_refdef.vieworg[2] > ent->origin[2] + 30)
		r_refdef.vieworg[2] = ent->origin[2] + 30;
}

void V_CalcViewRoll (void)
{
	float		side;

	side = V_CalcRoll (cl_entities[cl.viewentity].angles, cl.velocity);
	r_refdef.viewangles[ROLL] += side;

	if (v_dmg_time > 0)
	{
		r_refdef.viewangles[ROLL] += v_dmg_time/v_kicktime.value*v_dmg_roll;
		r_refdef.viewangles[PITCH] += v_dmg_time/v_kicktime.value*v_dmg_pitch;
		v_dmg_time -= host_frametime;
	}

	if (cl.stats[STAT_HEALTH] <= 0)
	{
		r_refdef.viewangles[ROLL] = 80;	// dead view angle
		return;
	}
}

void V_SetContentsColor (int contents)
{
	switch (contents)
	{
	case CONTENTS_EMPTY:
	case CONTENTS_SOLID:
		cl.cshifts[CSHIFT_CONTENTS] = cshift_empty;
		break;
	case CONTENTS_LAVA:
		cl.cshifts[CSHIFT_CONTENTS] = cshift_lava;
		break;
	case CONTENTS_SLIME:
		cl.cshifts[CSHIFT_CONTENTS] = cshift_slime;
		break;
	default:
		cl.cshifts[CSHIFT_CONTENTS] = cshift_water;
	}
}

void V_CalcPowerupCshift (void)
{
	if (cl.items & IT_QUAD)
	{
		cl.cshifts[CSHIFT_POWERUP].destcolor[0] = 0;
		cl.cshifts[CSHIFT_POWERUP].destcolor[1] = 0;
		cl.cshifts[CSHIFT_POWERUP].destcolor[2] = 255;
		cl.cshifts[CSHIFT_POWERUP].percent = 30;
	}
	else if (cl.items & IT_SUIT)
	{
		cl.cshifts[CSHIFT_POWERUP].destcolor[0] = 0;
		cl.cshifts[CSHIFT_POWERUP].destcolor[1] = 255;
		cl.cshifts[CSHIFT_POWERUP].destcolor[2] = 0;
		cl.cshifts[CSHIFT_POWERUP].percent = 20;
	}
	else if (cl.items & IT_INVISIBILITY)
	{
		cl.cshifts[CSHIFT_POWERUP].destcolor[0] = 100;
		cl.cshifts[CSHIFT_POWERUP].destcolor[1] = 100;
		cl.cshifts[CSHIFT_POWERUP].destcolor[2] = 100;
		cl.cshifts[CSHIFT_POWERUP].percent = 100;
	}
	else if (cl.items & IT_INVULNERABILITY)
	{
		cl.cshifts[CSHIFT_POWERUP].destcolor[0] = 255;
		cl.cshifts[CSHIFT_POWERUP].destcolor[1] = 255;
		cl.cshifts[CSHIFT_POWERUP].destcolor[2] = 0;
		cl.cshifts[CSHIFT_POWERUP].percent = 30;
	}
	else
		cl.cshifts[CSHIFT_POWERUP].percent = 0;
}

void V_StartPitchDrift (void)
{
	if (cl.laststop == cl.time)
	{
		return;		// something else is keeping it from drifting
	}
	if (cl.nodrift || !cl.pitchvel)
	{
		cl.pitchvel = v_centerspeed.value;
		cl.nodrift = 0;
		cl.driftmove = 0;
	}
}

void V_DriftPitch (void)
{
	float		delta, move;

	if (noclip_anglehack || !cl.onground || cls.demoplayback )
	{
		cl.driftmove = 0;
		cl.pitchvel = 0;
		return;
	}

	if (cl.nodrift)
	{
		if ( fabs(cl.cmd.forwardmove) < cl_forwardspeed.value)
			cl.driftmove = 0;
		else
			cl.driftmove += host_frametime;

		if ( cl.driftmove > v_centermove.value)
		{
			V_StartPitchDrift ();
		}
		return;
	}

	delta = cl.idealpitch - cl.viewangles[PITCH];

	if (!delta)
	{
		cl.pitchvel = 0;
		return;
	}

	move = host_frametime * cl.pitchvel;
	cl.pitchvel += host_frametime * v_centerspeed.value;

	if (delta > 0)
	{
		if (move > delta)
		{
			cl.pitchvel = 0;
			move = delta;
		}
		cl.viewangles[PITCH] += move;
	}
	else if (delta < 0)
	{
		if (move > -delta)
		{
			cl.pitchvel = 0;
			move = -delta;
		}
		cl.viewangles[PITCH] -= move;
	}
}

// ---- test harness wrappers ----

float vref_calc_roll(vec3_t angles, vec3_t velocity, float rollangle, float rollspeed) {
	cl_rollangle.value = rollangle;
	cl_rollspeed.value = rollspeed;
	return V_CalcRoll(angles, velocity);
}

float vref_calc_bob(double time, vec3_t velocity, float bob, float bobcycle, float bobup) {
	cl.time = time;
	cl.velocity[0] = velocity[0];
	cl.velocity[1] = velocity[1];
	cl.velocity[2] = velocity[2];
	cl_bob.value = bob;
	cl_bobcycle.value = bobcycle;
	cl_bobup.value = bobup;
	return V_CalcBob();
}

void vref_calc_blend(const int *percents, const int *destcolors, float cshiftpercent, float *out) {
	gl_cshiftpercent.value = cshiftpercent;
	for (int j = 0; j < NUM_CSHIFTS; j++) {
		cl.cshifts[j].percent = percents[j];
		cl.cshifts[j].destcolor[0] = destcolors[j*3+0];
		cl.cshifts[j].destcolor[1] = destcolors[j*3+1];
		cl.cshifts[j].destcolor[2] = destcolors[j*3+2];
	}
	V_CalcBlend();
	out[0] = v_blend[0]; out[1] = v_blend[1]; out[2] = v_blend[2]; out[3] = v_blend[3];
}

void vref_add_idle(float *viewangles, double time, float idlescale,
                   float iroll_cycle, float iroll_level, float ipitch_cycle,
                   float ipitch_level, float iyaw_cycle, float iyaw_level) {
	cl.time = time;
	v_idlescale.value = idlescale;
	v_iroll_cycle.value = iroll_cycle;   v_iroll_level.value = iroll_level;
	v_ipitch_cycle.value = ipitch_cycle; v_ipitch_level.value = ipitch_level;
	v_iyaw_cycle.value = iyaw_cycle;      v_iyaw_level.value = iyaw_level;
	r_refdef.viewangles[0] = viewangles[0];
	r_refdef.viewangles[1] = viewangles[1];
	r_refdef.viewangles[2] = viewangles[2];
	V_AddIdle();
	viewangles[0] = r_refdef.viewangles[0];
	viewangles[1] = r_refdef.viewangles[1];
	viewangles[2] = r_refdef.viewangles[2];
}

void vref_bound_offsets(float *vieworg, vec3_t ent_origin) {
	cl.viewentity = 0;
	cl_entities[0].origin[0] = ent_origin[0];
	cl_entities[0].origin[1] = ent_origin[1];
	cl_entities[0].origin[2] = ent_origin[2];
	r_refdef.vieworg[0] = vieworg[0];
	r_refdef.vieworg[1] = vieworg[1];
	r_refdef.vieworg[2] = vieworg[2];
	V_BoundOffsets();
	vieworg[0] = r_refdef.vieworg[0];
	vieworg[1] = r_refdef.vieworg[1];
	vieworg[2] = r_refdef.vieworg[2];
}

void vref_calc_view_roll(float *viewangles, vec3_t ent_angles, vec3_t velocity,
                         float rollangle, float rollspeed, float *dmg_time,
                         float kicktime, float dmg_roll, float dmg_pitch,
                         double frametime, int health) {
	cl_rollangle.value = rollangle;
	cl_rollspeed.value = rollspeed;
	cl.viewentity = 0;
	cl_entities[0].angles[0] = ent_angles[0];
	cl_entities[0].angles[1] = ent_angles[1];
	cl_entities[0].angles[2] = ent_angles[2];
	cl.velocity[0] = velocity[0];
	cl.velocity[1] = velocity[1];
	cl.velocity[2] = velocity[2];
	r_refdef.viewangles[0] = viewangles[0];
	r_refdef.viewangles[1] = viewangles[1];
	r_refdef.viewangles[2] = viewangles[2];
	v_dmg_time = *dmg_time;
	v_kicktime.value = kicktime;
	v_dmg_roll = dmg_roll;
	v_dmg_pitch = dmg_pitch;
	host_frametime = frametime;
	cl.stats[STAT_HEALTH] = health;
	V_CalcViewRoll();
	viewangles[0] = r_refdef.viewangles[0];
	viewangles[1] = r_refdef.viewangles[1];
	viewangles[2] = r_refdef.viewangles[2];
	*dmg_time = v_dmg_time;
}

void vref_set_contents_color(int contents, int *out_destcolor, int *out_percent) {
	V_SetContentsColor(contents);
	out_destcolor[0] = cl.cshifts[CSHIFT_CONTENTS].destcolor[0];
	out_destcolor[1] = cl.cshifts[CSHIFT_CONTENTS].destcolor[1];
	out_destcolor[2] = cl.cshifts[CSHIFT_CONTENTS].destcolor[2];
	*out_percent = cl.cshifts[CSHIFT_CONTENTS].percent;
}

void vref_calc_powerup_cshift(int *destcolor, int *percent, int items) {
	cl.cshifts[CSHIFT_POWERUP].destcolor[0] = destcolor[0];
	cl.cshifts[CSHIFT_POWERUP].destcolor[1] = destcolor[1];
	cl.cshifts[CSHIFT_POWERUP].destcolor[2] = destcolor[2];
	cl.cshifts[CSHIFT_POWERUP].percent = *percent;
	cl.items = items;
	V_CalcPowerupCshift();
	destcolor[0] = cl.cshifts[CSHIFT_POWERUP].destcolor[0];
	destcolor[1] = cl.cshifts[CSHIFT_POWERUP].destcolor[1];
	destcolor[2] = cl.cshifts[CSHIFT_POWERUP].destcolor[2];
	*percent = cl.cshifts[CSHIFT_POWERUP].percent;
}

void vref_drift_pitch(float *pitchvel, float *driftmove, int *nodrift, double *laststop,
                      float *viewangles_pitch, int nclip, int onground, int demoplayback,
                      float forwardmove, float forwardspeed, double frametime,
                      float centermove, float centerspeed, float idealpitch, double time) {
	noclip_anglehack = nclip;
	cls.demoplayback = demoplayback;
	cl.onground = onground;
	cl.nodrift = *nodrift;
	cl.cmd.forwardmove = forwardmove;
	cl.driftmove = *driftmove;
	cl.pitchvel = *pitchvel;
	cl.idealpitch = idealpitch;
	cl.viewangles[PITCH] = *viewangles_pitch;
	cl.laststop = *laststop;
	cl.time = time;
	cl_forwardspeed.value = forwardspeed;
	v_centermove.value = centermove;
	v_centerspeed.value = centerspeed;
	host_frametime = frametime;
	V_DriftPitch();
	*pitchvel = cl.pitchvel;
	*driftmove = cl.driftmove;
	*nodrift = cl.nodrift;
	*laststop = cl.laststop;
	*viewangles_pitch = cl.viewangles[PITCH];
}
