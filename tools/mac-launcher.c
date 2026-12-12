// Keep user data outside the signed application, including on read-only volumes.
#include <mach-o/dyld.h>
#include <limits.h>
#include <libgen.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(void) {
    char file[PATH_MAX], app[PATH_MAX], data[PATH_MAX];
    uint32_t len = sizeof file;
    const char *home = getenv("HOME");
    if (!home || _NSGetExecutablePath(file, &len) != 0 ||
        snprintf(app, sizeof app, "%s/../Resources/UFD", dirname(file)) >= PATH_MAX ||
        snprintf(data, sizeof data, "%s/Library/Application Support/UFD/UFD Files", home) >= PATH_MAX)
        return 1;
    execl(app, app, "--data-dir", data, (char *)NULL);
    perror("UFD");
    return 1;
}
