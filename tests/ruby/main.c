// Starts Ruby the way kompo's generated main.c does.
#include <ruby.h>

extern void Init_kompo_fs(void);
extern void kompo_fs_set_entrypoint_dir(const char *entrypoint_path);
extern void kompo_fs_hide_outside_context(void);

int main(int argc, char **argv)
{
  int c = argc + 3;
  char *argv2[c + 1];

  argv2[0] = argv[0];
  argv2[1] = (char *)"-r";
  argv2[2] = (char *)WD_PATH "/preload.rb";
  argv2[3] = (char *)WD_PATH "/main.rb";
  for (int i = 1; i < argc; i++) {
    argv2[i + 3] = argv[i];
  }
  argv2[c] = NULL;

  char **argv2_ptr = argv2;
  ruby_sysinit(&c, &argv2_ptr);
  RUBY_INIT_STACK;
  ruby_init();
  Init_kompo_fs();
  kompo_fs_set_entrypoint_dir(WD_PATH "/main.rb");

  void *node = ruby_options(c, argv2_ptr);
#ifndef KEEP_VISIBLE
  kompo_fs_hide_outside_context();
#endif
  return ruby_run_node(node);
}
