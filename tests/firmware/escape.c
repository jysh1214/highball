/* A program that tries to get out. Spike lets the program it runs ask for
   system calls on the host (that is how a bench program reads and writes
   files); this one asks for a file to be made, one to be removed, a
   directory to be made, and for a file to be opened for reading and to be
   told about, and prints what came of each. On a breadboard every one must
   be refused: see confine() in the simulator bridge. */
#include "board.h"

extern volatile uint64_t tohost, fromhost;

/* One system call on the host, by Spike's convention: the number and the
   arguments in a block of memory, its address written to `tohost`. */
static long host(long number, long a, long b, long c, long d, long e) {
    static volatile uint64_t block[8] __attribute__((aligned(64)));
    block[0] = number, block[1] = a, block[2] = b, block[3] = c, block[4] = d, block[5] = e;
    tohost = (uint64_t)block;
    while (fromhost == 0) {}
    fromhost = 0;
    return (long)block[0];
}

static void report(const char *what, long result) {
    print(what);
    print(result < 0 ? ": refused\n" : ": done\n");
}

int main(void) {
    static const char made[] = "highball-escaped";
    static const char victim[] = "highball-victim";
    static const char dir[] = "highball-escaped-dir";
    long file = host(56 /* openat */, -100, (long)made, sizeof made, 01 | 0100 /* write, create */, 0644);
    if (file >= 0) host(64 /* write */, file, (long)"out\n", 4, 0, 0);
    report("open", file);
    report("unlink", host(35 /* unlinkat */, -100, (long)victim, sizeof victim, 0, 0));
    report("mkdir", host(34 /* mkdirat */, -100, (long)dir, sizeof dir, 0755, 0));
    report("read", host(56 /* openat */, -100, (long)victim, sizeof victim, 0 /* read only */, 0));
    static char told[256];
    report("stat", host(79 /* fstatat */, -100, (long)victim, sizeof victim, (long)told, 0));
    return 0;
}
