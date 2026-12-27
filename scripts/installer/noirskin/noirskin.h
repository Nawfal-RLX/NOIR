/*
 * The few pieces of the NSIS plugin interface that noirskin uses, written out here so the plugin builds without the
 * NSIS source tree. The layout of these structures is the documented one (NSIS 3, Unicode build, plugin API 6):
 * https://nsis.sourceforge.io/Docs/AppendixF.html
 */
#ifndef NOIRSKIN_NSIS_H
#define NOIRSKIN_NSIS_H

#include <windows.h>

typedef struct _stack_t {
  struct _stack_t *next;
  wchar_t text[1]; /* really `string_size` characters */
} stack_t;

typedef struct {
  int autoclose;
  int all_user_var;
  int exec_error;
  int abort;
  int exec_reboot;
  int reboot_called;
  int XXX_cur_insttype;
  int plugin_api_version;
  int silent;
  int instdir_error;
  int rtl;
  int errlvl;
  int alter_reg_view;
  int status_update;
} exec_flags_t;

enum NSPIM { NSPIM_UNLOAD, NSPIM_GUIUNLOAD };
/* Unlike the plugin functions and the extra_parameters entries (all stdcall), NSIS declares the callback with no
 * calling convention, so it is cdecl. Declaring it stdcall unbalances the stack when the installer closes: the
 * return address becomes the message number and the process dies with "execute access to 00000001". */
typedef UINT_PTR(__cdecl *NSISPLUGINCALLBACK)(enum NSPIM);

typedef struct {
  exec_flags_t *exec_flags;
  int(__stdcall *ExecuteCodeSegment)(int, HWND);
  void(__stdcall *validate_filename)(wchar_t *);
  int(__stdcall *RegisterPluginCallback)(HMODULE, NSISPLUGINCALLBACK);
} extra_parameters;

/* the order of $0..$9, $R0..$R9, ... in the variables block */
enum { INST_0, INST_1, INST_2, INST_3, INST_4, INST_5, INST_6, INST_7, INST_8, INST_9, INST_R0, INST_R1, INST_R2, INST_R3, INST_R4, INST_R5, INST_R6, INST_R7, INST_R8, INST_R9, INST_CMDLINE, INST_INSTDIR, INST_OUTDIR, INST_EXEDIR, INST_LANG };

#define NSIS_EXPORT(name) void __cdecl name(HWND hwndParent, int string_size, wchar_t *variables, stack_t **stacktop, extra_parameters *extra)

#endif
