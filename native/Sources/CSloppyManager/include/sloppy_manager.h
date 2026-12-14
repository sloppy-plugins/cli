#pragma once
#include <stddef.h>
typedef struct PluginHost PluginHost;
char *sloppy_manager_create(const char *configuration, PluginHost **output);
char *sloppy_manager_call(PluginHost *manager, const char *request);
void sloppy_manager_destroy(PluginHost *manager);
void sloppy_manager_string_free(char *value);
