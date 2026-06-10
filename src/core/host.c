#include "quakedef.h"
#include <setjmp.h>

// host.c -> Rust (rust/quakecore/src/host.rs). The only residue is what stable Rust
// cannot express: the three variadic functions (vsprintf — Rust can't DEFINE a
// C-variadic) reduced to thin shims forwarding the formatted string to the Rust
// post-format helpers (host_*_msg), and _Host_Frame's setjmp landing pad (setjmp
// must return into its own still-live frame; jmp_buf has no portable Rust type).

jmp_buf host_abortserver;

extern void host_endgame_msg(const char *msg);
extern int host_error_begin(void);
extern void host_error_msg(const char *msg);
extern void host_clientcommands_msg(const char *msg);
extern void host_frame_body(float time);

void Host_EndGame(char *message, ...) {
  va_list argptr;
  char string[1024];
  va_start(argptr, message);
  vsprintf(string, message, argptr);
  va_end(argptr);
  host_endgame_msg(string);
  longjmp(host_abortserver, 1);
}

void Host_Error(char *error, ...) {
  va_list argptr;
  char string[1024];
  if (host_error_begin())
    Sys_Error("Host_Error: recursively entered");
  va_start(argptr, error);
  vsprintf(string, error, argptr);
  va_end(argptr);
  host_error_msg(string);
  longjmp(host_abortserver, 1);
}

void Host_ClientCommands(char *fmt, ...) {
  va_list argptr;
  char string[1024];
  va_start(argptr, fmt);
  vsprintf(string, fmt, argptr);
  va_end(argptr);
  host_clientcommands_msg(string);
}

// setjmp landing pad: Host_Error/EndGame longjmp here to abort the server frame.
void _Host_Frame(float time) {
  if (setjmp(host_abortserver))
    return;
  host_frame_body(time);
}

// --- server helpers that live in host.c (not in host.rs's port scope): 
// SV_ClientPrintf/BroadcastPrintf are variadic (stay C); SV_DropClient kept with them.

void SV_ClientPrintf (char *fmt, ...)
{
	va_list		argptr;
	char		string[1024];
	
	va_start (argptr,fmt);
	vsprintf (string, fmt,argptr);
	va_end (argptr);
	
	MSG_WriteByte (&host_client->message, svc_print);
	MSG_WriteString (&host_client->message, string);
}

void SV_BroadcastPrintf (char *fmt, ...)
{
	va_list		argptr;
	char		string[1024];
	int			i;
	
	va_start (argptr,fmt);
	vsprintf (string, fmt,argptr);
	va_end (argptr);
	
	for (i=0 ; i<svs.maxclients ; i++)
		if (svs.clients[i].active && svs.clients[i].spawned)
		{
			MSG_WriteByte (&svs.clients[i].message, svc_print);
			MSG_WriteString (&svs.clients[i].message, string);
		}
}

void SV_DropClient (qboolean crash)
{
	int		saveSelf;
	int		i;
	client_t *client;

	if (!crash)
	{
		// send any final messages (don't check for errors)
		if (NET_CanSendMessage (host_client->netconnection))
		{
			MSG_WriteByte (&host_client->message, svc_disconnect);
			NET_SendMessage (host_client->netconnection, &host_client->message);
		}
	
		if (host_client->edict && host_client->spawned)
		{
		// call the prog function for removing a client
		// this will set the body to a dead frame, among other things
			saveSelf = pr_global_struct->self;
			pr_global_struct->self = EDICT_TO_PROG(host_client->edict);
			PR_ExecuteProgram (pr_global_struct->ClientDisconnect);
			pr_global_struct->self = saveSelf;
		}

		Sys_Printf ("Client %s removed\n",host_client->name);
	}

// break the net connection
	NET_Close (host_client->netconnection);
	host_client->netconnection = NULL;

// free the client (the body stays around)
	host_client->active = false;
	host_client->name[0] = 0;
	host_client->old_frags = -999999;
	net_activeconnections--;

// send notification to all clients
	for (i=0, client = svs.clients ; i<svs.maxclients ; i++, client++)
	{
		if (!client->active)
			continue;
		MSG_WriteByte (&client->message, svc_updatename);
		MSG_WriteByte (&client->message, host_client - svs.clients);
		MSG_WriteString (&client->message, "");
		MSG_WriteByte (&client->message, svc_updatefrags);
		MSG_WriteByte (&client->message, host_client - svs.clients);
		MSG_WriteShort (&client->message, 0);
		MSG_WriteByte (&client->message, svc_updatecolors);
		MSG_WriteByte (&client->message, host_client - svs.clients);
		MSG_WriteByte (&client->message, 0);
	}
}
