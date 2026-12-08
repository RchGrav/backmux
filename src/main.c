#include "backmux/config.h"
#include <strings.h>

int backmux_cli_main(int argc, char **argv);

int main(int argc, char **argv) {
    /* While backmux connect -p signs in, ssh runs this program as its
     * SSH_ASKPASS, with its question as the one argument
     * (runtime/connect.c): a password question gets the password from the
     * file BACKMUX_ASKPASS names, and any other is refused. */
    const char *from = getenv("BACKMUX_ASKPASS");
    if (from && argc == 2) {
        char password[256];
        bool asks = false;
        for (const char *c = argv[1]; *c && !asks; c++) asks = !strncasecmp(c, "password", 8);
        int fd = asks ? open(from, O_RDONLY | O_NOFOLLOW) : -1;
        ssize_t n = fd >= 0 ? read(fd, password, sizeof(password) - 1) : -1;
        if (fd >= 0) close(fd);
        if (n < 0) return 1;
        printf("%.*s\n", (int)n, password);
        return 0;
    }
    /* Started with stdin, stdout, or stderr closed (`backmux ... <&-`), the
     * next file backmux opened would land on that number - a console socket
     * read as its own input, a log written as its output. Hold each closed
     * one open on /dev/null first, as a well-behaved program does. */
    for (int fd = 0; fd <= 2; fd++) {
        if (fcntl(fd, F_GETFD) == -1 && errno == EBADF) {
            int nul = open("/dev/null", fd == 0 ? O_RDONLY : O_WRONLY);
            if (nul >= 0 && nul != fd) close(nul); /* fd was taken meanwhile: nothing to hold */
        }
    }
    return backmux_cli_main(argc, argv);
}
