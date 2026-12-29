// A control experiment with no NOIR code in it: a plain GTK3 window goes full screen and, 1.5 seconds later, opens a Save
// dialog. scripts/dev/controls/fullscreen-dialog.mjs builds it, runs it under Xvfb + i3 and reports what happens to the
// window's full-screen state and to the dialog. docs/SCREENSHOTS.md says what it showed (calling gtk_window_present() on
// the dialog makes i3 4.23 take the window out of full screen; leaving that call out does not).
//
//   argv[1]  "parented" (modal and transient for the window, what NOIR does), "unparented" (no parent, what the dialog
//            plugin did before), or "nonmodal" (transient only)
//   argv[2]  "nopresent" leaves gtk_window_present() out
#include <gtk/gtk.h>
#include <stdio.h>
#include <string.h>

static GtkWidget *win;
static const char *mode = "parented";
static int do_present = 1;

static gboolean on_state(GtkWidget *w, GdkEventWindowState *e, gpointer d) {
  printf("window-state changed=0x%x new=0x%x fullscreen=%d\n", (unsigned)e->changed_mask, (unsigned)e->new_window_state,
         !!(e->new_window_state & GDK_WINDOW_STATE_FULLSCREEN));
  fflush(stdout);
  return FALSE;
}
static gboolean close_dialog(gpointer d) {
  printf("closing the dialog\n"); fflush(stdout);
  gtk_widget_destroy(GTK_WIDGET(d));
  return FALSE;
}
static gboolean open_dialog(gpointer d) {
  printf("opening the dialog (%s)\n", mode); fflush(stdout);
  GtkWindow *parent = strcmp(mode, "unparented") == 0 ? NULL : GTK_WINDOW(win);
  GtkWidget *dlg = gtk_file_chooser_dialog_new("Save Screenshot", parent, GTK_FILE_CHOOSER_ACTION_SAVE,
                                               "_Cancel", GTK_RESPONSE_CANCEL, "_Save", GTK_RESPONSE_ACCEPT, NULL);
  if (strcmp(mode, "parented") == 0) {
    gtk_window_set_modal(GTK_WINDOW(dlg), TRUE);
    gtk_window_set_destroy_with_parent(GTK_WINDOW(dlg), TRUE);
  }
  gtk_widget_show_all(dlg);
  if (do_present) gtk_window_present(GTK_WINDOW(dlg));
  g_timeout_add(3000, close_dialog, dlg);
  return FALSE;
}
static gboolean quit(gpointer d) { gtk_main_quit(); return FALSE; }

int main(int argc, char **argv) {
  gtk_init(&argc, &argv);
  if (argc > 1) mode = argv[1];
  if (argc > 2 && strcmp(argv[2], "nopresent") == 0) do_present = 0;
  win = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  gtk_window_set_title(GTK_WINDOW(win), "CTL");
  gtk_window_set_default_size(GTK_WINDOW(win), 800, 600);
  g_signal_connect(win, "window-state-event", G_CALLBACK(on_state), NULL);
  gtk_widget_show_all(win);
  gtk_window_fullscreen(GTK_WINDOW(win));
  g_timeout_add(1500, open_dialog, NULL);
  g_timeout_add(7000, quit, NULL);
  gtk_main();
  return 0;
}
