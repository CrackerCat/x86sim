// X86SIM_A64_SYSCALL_LOG: a guest's own XNU system calls (svc #0x80, h_xnu_syscall) with their arguments and results
// (x86sim#264: a Unity player's integrity checks through a raw-syscall helper). Off by default: h_xnu_syscall then
// logs each number once, without arguments. =N logs the first N calls of each number, =all every call. A run-time
// setting only: translated code is the same with it (the svc already leaves the block for the handler).
//
// One line per call, after it returns:
//   xnu syscall 338 stat64("/bin/bash", 0x16fdfe8a0) = 0 {mode 0100755 size 1054624} (lr 0x... UnityFramework+0x...)
//   xnu syscall 33 access("/Applications/Cydia.app", 0) = error 2 ENOENT (lr ...)
// Arguments are decoded where XNU's syscalls.master gives them a meaning: paths as strings, file descriptors with the
// Linux file they are open on, flags and addresses in hex, modes in octal, a sysctl MIB as integers with its name. A
// call's output is decoded for the calls integrity checks use (stat, statfs, sysctl's kinfo_proc p_flag / e_ppid,
// getdirentries' names, shared_region_check_np's address, readlink, csops). Guest memory is read with
// process_vm_readv: a bad pointer gives "<unreadable 0x...>", never a fault. Struct layouts are the arm64 (LP64) ones of
// the iOS SDK (checked against its headers): stat64, statfs64, kinfo_proc, direntry; 157 / 158 (statfs / fstatfs)
// write XNU's older user64_statfs.
#include "a64.h"
#include <sys/uio.h>
#include <unistd.h>
#include <algorithm>
#include <atomic>
#include <climits>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace a64 {
namespace {

// guest memory, unaligned and unchecked: false if any of it is unreadable
bool grd(u64 a, void *dst, size_t n) {
    if (!a || !n) return a && !n;
    iovec l{dst, n}, r{(void *)(a & GuestThread::kTbi), n};
    return process_vm_readv(getpid(), &l, 1, &r, 1, 0) == (ssize_t)n;
}
template <typename T> bool grd(u64 a, T &v) { return grd(a, &v, sizeof v); }

// printable, quoted, escaped; reads page by page so a string ending just before an unmapped page is still read
std::string gstr(u64 a, size_t max = 160, size_t len = SIZE_MAX) {
    if (!a) return "NULL";
    char buf[512];
    size_t n = 0;
    const size_t want = std::min(std::min(max, len), sizeof buf);
    bool nul = false;
    while (n < want && !nul) {
        const u64 p = a + n;
        size_t chunk = std::min<size_t>(want - n, 4096 - (p & 4095));
        if (!grd(p, buf + n, chunk)) {
            if (n) break;
            char t[48];
            snprintf(t, sizeof t, "<unreadable %#lx>", (unsigned long)a);
            return t;
        }
        for (size_t k = 0; k < chunk; k++)
            if (!buf[n + k] && len == SIZE_MAX) { chunk = k; nul = true; break; }
        n += chunk;
    }
    std::string s = "\"";
    for (size_t k = 0; k < n; k++) {
        const unsigned char c = buf[k];
        if (c == '"' || c == '\\') { s += '\\'; s += (char)c; }
        else if (c >= 0x20 && c < 0x7f) s += (char)c;
        else { char t[8]; snprintf(t, sizeof t, "\\x%02x", c); s += t; }
    }
    s += '"';
    if (!nul && n == want && len == SIZE_MAX) s += "...";
    return s;
}

std::string hex(u64 v) { char t[24]; snprintf(t, sizeof t, "%#lx", (unsigned long)v); return t; }

// an fd and the Linux file it is open on (Darling's descriptors are Linux ones)
std::string fdstr(u64 v) {
    const int fd = (int)v;
    std::string s = std::to_string(fd);
    if (fd < 0) return s;
    char p[64], l[256];
    snprintf(p, sizeof p, "/proc/self/fd/%d", fd);
    const ssize_t n = readlink(p, l, sizeof l - 1);
    if (n > 0) { l[n] = 0; s += " <"; s += l; s += '>'; }
    return s;
}

const char *errname(int e) {
    static const char *const n[] = {
        nullptr, "EPERM", "ENOENT", "ESRCH", "EINTR", "EIO", "ENXIO", "E2BIG", "ENOEXEC", "EBADF", "ECHILD",
        "EDEADLK", "ENOMEM", "EACCES", "EFAULT", "ENOTBLK", "EBUSY", "EEXIST", "EXDEV", "ENODEV", "ENOTDIR",
        "EISDIR", "EINVAL", "ENFILE", "EMFILE", "ENOTTY", "ETXTBSY", "EFBIG", "ENOSPC", "ESPIPE", "EROFS",
        "EMLINK", "EPIPE", "EDOM", "ERANGE", "EAGAIN"};
    if (e > 0 && e < (int)(sizeof n / sizeof *n)) return n[e];
    switch (e) {  // Darwin numbers
    case 45: return "ENOTSUP";
    case 62: return "ELOOP";
    case 63: return "ENAMETOOLONG";
    case 66: return "ENOTEMPTY";
    case 78: return "ENOSYS";
    case 102: return "EOPNOTSUPP";
    }
    return "";
}

// argument kinds: p path, f fd, x hex, i int, o octal mode, z size, P pointer (an output, decoded after the call),
// M sysctl MIB (name, namelen); p and P are checked for EFAULT (xnu_bad_pointer)
struct Call { int n; const char *name; const char *args; };
constexpr Call kCalls[] = {
    {1, "exit", "i"}, {2, "fork", ""}, {3, "read", "fPz"}, {4, "write", "fPz"}, {5, "open", "pxo"},
    {6, "close", "f"}, {7, "wait4", "iPxP"}, {9, "link", "pp"}, {10, "unlink", "p"}, {12, "chdir", "p"},
    {13, "fchdir", "f"}, {15, "chmod", "po"}, {16, "chown", "pii"}, {20, "getpid", ""}, {23, "setuid", "i"},
    {24, "getuid", ""}, {25, "geteuid", ""}, {26, "ptrace", "iixi"}, {33, "access", "px"}, {37, "kill", "ii"},
    {39, "getppid", ""}, {41, "dup", "f"}, {43, "getegid", ""}, {46, "sigaction", "iPP"}, {47, "getgid", ""},
    {48, "sigprocmask", "iPP"}, {54, "ioctl", "fxx"}, {57, "symlink", "pp"}, {58, "readlink", "pPz"},
    {59, "execve", "pPP"}, {73, "munmap", "xx"}, {74, "mprotect", "xxx"}, {75, "madvise", "xxi"},
    {90, "dup2", "ff"}, {92, "fcntl", "fix"}, {97, "socket", "iii"}, {98, "connect", "fPi"},
    {116, "gettimeofday", "PP"}, {128, "rename", "pp"}, {136, "mkdir", "po"}, {137, "rmdir", "p"},
    {153, "pread", "fPzx"}, {154, "pwrite", "fPzx"}, {157, "statfs", "pP"}, {158, "fstatfs", "fP"},
    {169, "csops", "iiPz"}, {170, "csops_audittoken", "iiPzP"}, {194, "getrlimit", "iP"}, {195, "setrlimit", "iP"},
    {197, "mmap", "xxxxfx"}, {199, "lseek", "fxi"}, {202, "__sysctl", "M"}, {220, "getattrlist", "pPPzx"},
    {274, "sysctlbyname", "pzPPPz"}, {294, "shared_region_check_np", "P"}, {327, "issetugid", ""},
    {336, "proc_info", "iiixPi"}, {338, "stat64", "pP"}, {339, "fstat64", "fP"}, {340, "lstat64", "pP"},
    {344, "getdirentries64", "fPzP"}, {345, "statfs64", "pP"}, {346, "fstatfs64", "fP"}, {347, "getfsstat64", "Pzi"},
    {362, "kqueue", ""}, {396, "read_nocancel", "fPz"}, {397, "write_nocancel", "fPz"},
    {398, "open_nocancel", "pxo"}, {399, "close_nocancel", "f"}, {463, "openat", "fpxo"},
    {466, "faccessat", "fpxx"}, {470, "fstatat64", "fpPx"}, {472, "unlinkat", "fpx"}, {473, "readlinkat", "fpPz"},
    {500, "getentropy", "Pz"},
};
const Call *find_call(long n) {
    for (const auto &c : kCalls) if (c.n == n) return &c;
    return nullptr;
}

const char *mib_top(int v) {
    static const char *const n[] = {"sysctl", "kern", "vm", "vfs", "net", "debug", "hw", "machdep", "user"};
    return v >= 0 && v < 9 ? n[v] : nullptr;
}
const char *mib_kern(int v) {
    switch (v) {
    case 1: return "ostype"; case 2: return "osrelease"; case 3: return "osrevision"; case 4: return "version";
    case 6: return "maxproc"; case 8: return "argmax"; case 9: return "securelevel"; case 10: return "hostname";
    case 14: return "proc"; case 21: return "boottime"; case 38: return "procargs"; case 49: return "procargs2";
    case 59: return "usrstack64"; case 65: return "osversion";
    }
    return nullptr;
}
const char *mib_hw(int v) {
    switch (v) {
    case 1: return "machine"; case 2: return "model"; case 3: return "ncpu"; case 5: return "physmem";
    case 7: return "pagesize"; case 12: return "machine_arch"; case 24: return "memsize"; case 25: return "availcpu";
    }
    return nullptr;
}
const char *mib_proc(int v) {
    static const char *const n[] = {"all", "pid", "pgrp", "session", "tty", "uid", "ruid"};
    return v >= 0 && v < 7 ? n[v] : nullptr;
}
const char *mib_sysctl(int v) {
    switch (v) { case 1: return "name"; case 2: return "next"; case 3: return "name2oid"; case 4: return "oidfmt"; }
    return nullptr;
}

// "{1, 14, 1, 1234} kern.proc.pid.1234"
std::string mib_str(const int *m, int len) {
    std::string s = "{";
    for (int k = 0; k < len; k++) s += (k ? ", " : "") + std::to_string(m[k]);
    s += '}';
    const char *a = len ? mib_top(m[0]) : nullptr;
    if (!a) return s;
    s += ' '; s += a;
    for (int k = 1; k < len; k++) {
        const char *b = nullptr;
        if (k == 1) b = m[0] == 1 ? mib_kern(m[1]) : m[0] == 6 ? mib_hw(m[1]) : m[0] == 0 ? mib_sysctl(m[1]) : nullptr;
        else if (k == 2 && m[0] == 1 && m[1] == 14) b = mib_proc(m[2]);
        s += '.';
        s += b ? b : std::to_string(m[k]);
    }
    return s;
}

std::string arg_str(char kind, u64 v) {
    switch (kind) {
    case 'p': return gstr(v, 300);
    case 'f': return fdstr(v);
    case 'i': return std::to_string((int)v);
    case 'z': return std::to_string((unsigned long)v);
    case 'o': { char t[24]; snprintf(t, sizeof t, "0%o", (unsigned)v); return t; }
    default: return hex(v);
    }
}

std::string fmt(const char *f, ...) __attribute__((format(printf, 1, 2)));
std::string fmt(const char *f, ...) {
    char t[512];
    va_list ap; va_start(ap, f);
    vsnprintf(t, sizeof t, f, ap);
    va_end(ap);
    return t;
}

std::string mntflags(u64 f) {
    std::string s = hex(f);
    static const struct { u64 bit; const char *name; } k[] = {
        {0x1, "RDONLY"}, {0x8, "NOSUID"}, {0x1000, "LOCAL"}, {0x4000, "ROOTFS"}, {0x8000, "DOVOLFS"},
        {0x100000, "DONTBROWSE"}, {0x800000, "JOURNALED"}, {0x40000000, "SNAPSHOT"}};
    std::string b;
    for (const auto &e : k) if (f & e.bit) { b += b.empty() ? "" : "|"; b += e.name; }
    return b.empty() ? s : s + " " + b;
}

// what the call wrote (success only)
std::string decode_out(long n, const u64 *a, u64 r0) {
    switch (n) {
    case 338: case 339: case 340: case 470: {  // struct stat64: st_mode u16 @4, st_uid @16, st_size @96
        const u64 st = a[n == 470 ? 2 : 1];
        uint16_t mode; uint32_t uid; int64_t size;
        if (!grd(st + 4, mode) || !grd(st + 16, uid) || !grd(st + 96, size)) return "";
        return fmt("{mode 0%o uid %u size %ld}", mode, uid, (long)size);
    }
    case 157: case 158: case 345: case 346: {
        // 157/158 user64_statfs: f_flags long @80, f_fstypename[15] @104, f_mntonname[90] @119, f_mntfromname[90] @209;
        // 345/346 statfs64: f_flags u32 @64, f_fstypename[16] @72, f_mntonname[1024] @88, f_mntfromname @1112
        const bool old = n < 300;
        u64 flags = 0;
        uint32_t f32;
        if (old ? !grd(a[1] + 80, flags) : !grd(a[1] + 64, f32)) return "";
        if (!old) flags = f32;
        return fmt("{type %s flags %s on %s from %s}", gstr(a[1] + (old ? 104 : 72), old ? 15 : 16).c_str(),
                   mntflags(flags).c_str(), gstr(a[1] + (old ? 119 : 88), old ? 90 : 200).c_str(),
                   gstr(a[1] + (old ? 209 : 1112), old ? 90 : 200).c_str());
    }
    case 347: {  // getfsstat64(buf, bufsize, flags): r0 mounts (statfs64, 2168 bytes each)
        if (!a[0]) return fmt("{%ld mounts}", (long)r0);
        std::string s = "{";
        for (u64 k = 0; k < r0 && k < 8; k++) {
            const u64 b = a[0] + k * 2168;
            uint32_t f = 0;
            grd(b + 64, f);
            s += fmt("%s%s %s %s", k ? "; " : "", gstr(b + 88, 64).c_str(), gstr(b + 72, 16).c_str(), mntflags(f).c_str());
        }
        return s + (r0 > 8 ? "; ...}" : "}");
    }
    case 294: {  // shared_region_check_np(uint64_t *start)
        u64 v;
        return grd(a[0], v) ? "{start " + hex(v) + " " + where(v) + "}" : "";
    }
    case 58: case 473: return "{" + gstr(a[n == 58 ? 1 : 2], 300, (size_t)r0) + "}";
    case 344: {  // struct direntry: d_reclen u16 @16, d_namlen u16 @18, d_name @21
        std::string s = "{";
        u64 off = 0;
        int k = 0;
        for (; off < r0 && k < 24; k++) {
            uint16_t rl, nl;
            if (!grd(a[1] + off + 16, rl) || !grd(a[1] + off + 18, nl) || !rl) break;
            s += (k ? " " : "") + gstr(a[1] + off + 21, 64, nl);
            off += rl;
        }
        return s + (off < r0 ? " ...}" : "}");
    }
    case 169: case 170: {  // csops(pid, ops, buf, size): CS_OPS_STATUS (0) answers the code signing flags
        uint32_t f;
        if (a[1] != 0 || !grd(a[2], f)) return "";
        return fmt("{cs flags %#x%s}", f, f & 0x10000000 ? " CS_DEBUGGED" : "");
    }
    }
    return "";
}

// __sysctl(name, namelen, oldp, oldlenp, newp, newlen): the MIB, and what came back in oldp (sysctlbyname's oldp and
// oldlenp are in the same places)
std::string sysctl_args(const u64 *a, int *mib, int *mlen) {
    *mlen = 0;
    const int len = (int)a[1];
    if (len > 0 && len <= 24 && grd(a[0], mib, (size_t)len * 4)) *mlen = len;
    std::string s = *mlen ? mib_str(mib, *mlen) : fmt("<name %#lx len %d>", (unsigned long)a[0], len);
    s += fmt(", %#lx, %#lx", (unsigned long)a[2], (unsigned long)a[3]);
    s += ", " + hex(a[4]) + ", " + std::to_string((unsigned long)a[5]);
    if (*mlen >= 2 && mib[0] == 0 && mib[1] == 3 && a[4]) s += " " + gstr(a[4], 200, (size_t)a[5]);  // name2oid
    return s;
}
std::string sysctl_out(const u64 *a, const int *mib, int mlen) {
    u64 len = 0;
    if (!a[3] || !grd(a[3], len)) return "";
    if (!a[2]) return fmt("{size %lu}", (unsigned long)len);
    std::string s = fmt("{len %lu", (unsigned long)len);
    if (mlen >= 3 && mib[0] == 1 && mib[1] == 14) {  // kern.proc: kinfo_proc[], 648 bytes each
        s += fmt(", %lu kinfo_proc", (unsigned long)(len / 648));
        if (len >= 648) {  // p_flag @32, p_pid @40, p_comm[17] @243, e_ppid @560
            int32_t flag = 0, pid = 0, ppid = 0;
            grd(a[2] + 32, flag); grd(a[2] + 40, pid); grd(a[2] + 560, ppid);
            s += fmt(": pid %d ppid %d comm %s p_flag %#x%s", pid, ppid, gstr(a[2] + 243, 17).c_str(), flag,
                     flag & 0x800 ? " P_TRACED" : " (not P_TRACED)");
        }
        return s + "}";
    }
    if (mlen >= 2 && mib[0] == 0 && mib[1] == 3) {  // name2oid: the OID's integers
        int oid[24];
        const int k = (int)std::min<u64>(len / 4, 24);
        if (k && grd(a[2], oid, (size_t)k * 4)) s += ": " + mib_str(oid, k);
        return s + "}";
    }
    unsigned char b[256];
    const size_t got = std::min<u64>(len, sizeof b);
    if (!got || !grd(a[2], b, got)) return s + "}";
    bool text = got == len && !b[got - 1];  // a string: printable, NUL-terminated
    for (size_t k = 0; text && k + 1 < got; k++) text = b[k] >= 0x20 && b[k] < 0x7f;
    if (text) return s + ": " + gstr(a[2], got) + "}";
    if (len == 4 || len == 8) {
        int64_t v = 0;
        if (len == 4) { int32_t w; memcpy(&w, b, 4); v = w; }
        else memcpy(&v, b, 8);
        return s + fmt(": %ld (%#lx)}", (long)v, (unsigned long)v);
    }
    return s + "}";
}

}  // namespace

// a pointer argument (path, buffer, sysctl's name / oldp / oldlenp / newp) that points at nothing: XNU's copyin /
// copyout answer EFAULT, but Darling reads and writes them in user space, so the call faulted in its own code (a fatal
// native fault), as h_path_efault for the thunks. One byte is checked (a string or buffer crossing into an unmapped
// page, or read-only memory written, still faults); NULL and a buffer of size 0 are left to the call.
bool xnu_bad_pointer(long n, const u64 *a) {
    char b;
    auto bad = [&](u64 p) { return p && !grd(p, &b, 1); };
    if (n == 202) return (a[1] && bad(a[0])) || bad(a[2]) || bad(a[3]) || (a[5] && bad(a[4]));
    const Call *c = find_call(n);
    for (int k = 0; c && c->args[k]; k++) {
        const char t = c->args[k];
        if ((t == 'p' || t == 'P') && !(t == 'P' && c->args[k + 1] == 'z' && !a[k + 1]) && bad(a[k])) return true;
    }
    return false;
}

namespace {
long g_limit = -1;  // -1: not read yet; 0: off
std::atomic<u32> g_count[1024];

}  // namespace

bool xnu_log_want(int slot) {
    long lim = __atomic_load_n(&g_limit, __ATOMIC_RELAXED);
    if (lim < 0) {
        const char *e = getenv("X86SIM_A64_SYSCALL_LOG");
        lim = !e || !*e ? 0 : !strcmp(e, "all") ? LONG_MAX : std::max(0L, strtol(e, nullptr, 0));
        __atomic_store_n(&g_limit, lim, __ATOMIC_RELAXED);
        if (lim) logf("X86SIM_A64_SYSCALL_LOG=%s: logging raw XNU syscalls (svc #0x80) with arguments and results", e);
    }
    if (!lim || slot < 0 || slot >= 1024) return false;
    return lim == LONG_MAX || g_count[slot].fetch_add(1, std::memory_order_relaxed) < (u64)lim;
}

void xnu_log_call(GuestThread &t, long n, bool indirect, bool mach, const char *routed, const u64 *a, u64 r0, u64 r1,
                  int e, u64 svc) {
    std::string s = fmt("xnu syscall %ld ", n);
    int mib[24], mlen = 0;
    const Call *c = mach ? nullptr : find_call(n);
    if (c) {
        s += c->name;
        s += '(';
        if (c->args[0] == 'M') s += sysctl_args(a, mib, &mlen);
        else
            for (int k = 0; c->args[k]; k++) s += (k ? ", " : "") + arg_str(c->args[k], a[k]);
        s += ')';
    } else {
        s += routed ? routed : mach ? "mach_trap" : "syscall";
        s += fmt("(%#lx, %#lx, %#lx, %#lx)", (unsigned long)a[0], (unsigned long)a[1], (unsigned long)a[2],
                 (unsigned long)a[3]);
    }
    if (mach) s += fmt(" = %#lx", (unsigned long)r0);
    else if (e) s += fmt(" = error %d %s", e, errname(e));
    else {
        s += fmt(" = %ld", (long)r0);
        if (n == 42) s += fmt(", %ld", (long)r1);
        if (n == 26 && (int)a[0] == 31) s += " (PT_DENY_ATTACH)";
        const std::string out = n == 202 || n == 274 ? sysctl_out(a, mib, mlen) : decode_out(n, a, r0);
        if (!out.empty()) s += " " + out;
    }
    s += fmt("%s (svc %s, lr %#lx %s)", indirect ? " [indirect]" : "", where(svc).c_str(), (unsigned long)t.x(30),
             where(t.x(30)).c_str());
    logf("%s", s.c_str());
}

}  // namespace a64
