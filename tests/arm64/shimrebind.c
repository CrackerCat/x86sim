// x86Sim (GitHub issue #231): an app that hooks functions by rewriting the symbol pointers of every loaded image (as a
// common hooking library does: each image's __got / __la_symbol_ptr entries for a name, found through the indirect
// symbol table, get the hook; the hook calls the "original", the value the last rewritten pointer held), with
// libsimshim inserted as on a phone. The executable's pointer, which dyld interposed, holds libsimshim's interposer
// and comes after libsimshim's own in the image list, so the interposer is the original; libsimshim's own pointers
// (the real functions, the interposing image's references are not interposed) are rewritten too. Before the fix the interposer called the real
// function through its own (now rewritten) pointer: hook -> interposer -> hook -> ... until the guest stack ran out
// ("guest stack overflow", every frame in libsimshim). Now every hooked call returns, through hook and interposer once.
// Usage: shimrebind.sim <guest path of libsimshim.dylib>: runs itself again with it in DYLD_INSERT_LIBRARIES. Prints
// "shimrebind: ok" and exits 0; exits 1 if a hook was not reached or a call failed (a recursion dies of the overflow).
// Built on Linux like the other probes (build/mac-build-arm64-tests.sh); run: tests/arm64/run.sh shimrebind.sim
// <guest path>/host/simshim/arm64/compat/libsimshim.dylib
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <mach-o/dyld.h>
#include <mach-o/loader.h>
#include <mach-o/nlist.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <unistd.h>

struct hook { const char *name; void *replacement; void **original; int calls; };
static int (*orig_getaddrinfo)(const char *, const char *, const struct addrinfo *, struct addrinfo **);
static int (*orig_connect)(int, const struct sockaddr *, socklen_t);
static int (*orig_close)(int);
static void *(*orig_dlopen)(const char *, int);
static struct hook hooks[4];
static int hook_getaddrinfo(const char *h, const char *s, const struct addrinfo *hi, struct addrinfo **r) { hooks[0].calls++; return orig_getaddrinfo(h, s, hi, r); }
static int hook_connect(int fd, const struct sockaddr *a, socklen_t l) { hooks[1].calls++; return orig_connect(fd, a, l); }
static int hook_close(int fd) { hooks[2].calls++; return orig_close(fd); }
static void *hook_dlopen(const char *p, int m) { hooks[3].calls++; return orig_dlopen(p, m); }

// every symbol pointer section of one image: entries named like a hook get the hook (the value it replaced becomes the
// original, so the last image's wins)
static int rebind_image(const struct mach_header_64 *mh, intptr_t slide) {
    const struct symtab_command *st = NULL;
    const struct dysymtab_command *dst = NULL;
    const struct segment_command_64 *linkedit = NULL;
    const struct load_command *lc = (const void *)(mh + 1);
    for (uint32_t i = 0; i < mh->ncmds; i++, lc = (const void *)((const char *)lc + lc->cmdsize)) {
        if (lc->cmd == LC_SYMTAB) st = (const void *)lc;
        else if (lc->cmd == LC_DYSYMTAB) dst = (const void *)lc;
        else if (lc->cmd == LC_SEGMENT_64 && !strcmp(((const struct segment_command_64 *)lc)->segname, SEG_LINKEDIT)) linkedit = (const void *)lc;
    }
    if (!st || !dst || !linkedit || !dst->nindirectsyms) return 0;
    if (mh->flags & MH_DYLIB_IN_CACHE) return 0;  // the shared cache's pointers are read-only here; enough without them
    const uintptr_t base = (uintptr_t)slide + linkedit->vmaddr - linkedit->fileoff;
    const struct nlist_64 *syms = (const void *)(base + st->symoff);
    const char *strs = (const char *)(base + st->stroff);
    const uint32_t *indirect = (const uint32_t *)(base + dst->indirectsymoff);
    int n = 0;
    lc = (const void *)(mh + 1);
    for (uint32_t i = 0; i < mh->ncmds; i++, lc = (const void *)((const char *)lc + lc->cmdsize)) {
        if (lc->cmd != LC_SEGMENT_64) continue;
        const struct segment_command_64 *seg = (const void *)lc;
        const struct section_64 *sec = (const void *)(seg + 1);
        for (uint32_t s = 0; s < seg->nsects; s++, sec++) {
            const uint32_t type = sec->flags & SECTION_TYPE;
            if (type != S_LAZY_SYMBOL_POINTERS && type != S_NON_LAZY_SYMBOL_POINTERS) continue;
            void **ptrs = (void **)((uintptr_t)slide + sec->addr);
            for (uint64_t k = 0; k < sec->size / sizeof(void *); k++) {
                const uint32_t si = indirect[sec->reserved1 + k];
                if (si & (INDIRECT_SYMBOL_ABS | INDIRECT_SYMBOL_LOCAL)) continue;
                const char *name = strs + syms[si].n_un.n_strx;
                for (int h = 0; h < (int) (sizeof hooks / sizeof hooks[0]); h++) {
                    if (strcmp(name, hooks[h].name) || ptrs[k] == hooks[h].replacement) continue;
                    *hooks[h].original = ptrs[k];
                    const uintptr_t page = (uintptr_t)&ptrs[k] & ~(uintptr_t)(getpagesize() - 1);
                    mprotect((void *)page, getpagesize(), PROT_READ | PROT_WRITE);
                    ptrs[k] = hooks[h].replacement;
                    n++;
                }
            }
        }
    }
    return n;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    if (!getenv("SHIMREBIND_CHILD")) {
        if (argc < 2) { printf("usage: shimrebind.sim <guest path of libsimshim.dylib>\n"); return 2; }
        setenv("DYLD_INSERT_LIBRARIES", argv[1], 1);
        setenv("SHIMREBIND_CHILD", argv[1], 1);
        execv(argv[0], argv);
        printf("shimrebind: exec failed: %d\n", errno);
        return 2;
    }
    const char *shim = getenv("SHIMREBIND_CHILD");
    if (!dlopen(shim, RTLD_NOLOAD)) { printf("shimrebind: %s is not loaded\n", shim); return 1; }
    hooks[0] = (struct hook){"_getaddrinfo", (void *)hook_getaddrinfo, (void **)&orig_getaddrinfo, 0};
    hooks[1] = (struct hook){"_connect", (void *)hook_connect, (void **)&orig_connect, 0};
    hooks[2] = (struct hook){"_close", (void *)hook_close, (void **)&orig_close, 0};
    hooks[3] = (struct hook){"_dlopen", (void *)hook_dlopen, (void **)&orig_dlopen, 0};
    int rebound = 0, shim_rebound = 0;
    for (uint32_t i = 0; i < _dyld_image_count(); i++) {
        const int n = rebind_image((const struct mach_header_64 *)_dyld_get_image_header(i), _dyld_get_image_vmaddr_slide(i));
        rebound += n;
        if (strstr(_dyld_get_image_name(i), "libsimshim")) shim_rebound += n;
    }
    printf("shimrebind: %d pointers rebound, %d of them in libsimshim\n", rebound, shim_rebound);
    Dl_info di;
    if (!orig_getaddrinfo || !dladdr((void *)orig_getaddrinfo, &di) || !strstr(di.dli_fname, "libsimshim")) {
        // the case of the issue needs the interposer as the original (else this checks nothing)
        printf("shimrebind: the original getaddrinfo is not libsimshim's interposer (%s)\n", orig_getaddrinfo && di.dli_fname ? di.dli_fname : "?");
        return 1;
    }

    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_STREAM}, *res = NULL;
    const int g = getaddrinfo("127.0.0.1", "80", &hints, &res);
    if (!g) freeaddrinfo(res);
    const int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in sa = {.sin_len = sizeof sa, .sin_family = AF_INET, .sin_port = htons(1), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    const int c = connect(fd, (const struct sockaddr *)&sa, sizeof sa);
    const int ce = errno;
    const int cl = close(fd);
    // libsimshim's dlopen interposer (the Metal hooks): through the hook once, and @loader_path still this executable's
    // directory (dyld takes it from the caller's address, which the interposer passes on with dlopen_from)
    char self[1024];
    const char *base = strrchr(argv[0], '/');
    snprintf(self, sizeof self, "@loader_path/%s", base ? base + 1 : argv[0]);
    const int dl = dlopen(self, RTLD_NOLOAD) != NULL;
    printf("shimrebind: getaddrinfo %d (hook %d), connect %d errno %d (hook %d), close %d (hook %d), dlopen %s %s (hook %d)\n", g, hooks[0].calls, c,
           c ? ce : 0, hooks[1].calls, cl, hooks[2].calls, self, dl ? "ok" : dlerror(), hooks[3].calls);
    const int ok = !g && cl == 0 && (c == 0 || ce == ECONNREFUSED) && dl && hooks[0].calls >= 1 && hooks[1].calls >= 1 && hooks[2].calls >= 1 &&
                   hooks[3].calls >= 1;
    printf("shimrebind: %s\n", ok ? "ok" : "FAILED");
    return ok ? 0 : 1;
}
