// tests/arm64/rootvol.c: the root volume as an arm64 iOS-simulator process sees it (#264), against what Apple's
// simulator sees on a Mac: "/" is the sealed system volume, MNT_ROOTFS and MNT_RDONLY, and so are the paths a Mac keeps
// on it (/System, /usr, /bin); the folders macOS firmlinks to its data volume (/private and so /var, /tmp, /etc,
// /Library, /Applications, /System/Volumes/Data, /usr/local) are writable. statfs, fstatfs and getfsstat agree.
// Darling's "/" is one writable overlay: before, every path there was writable and none MNT_ROOTFS, and a game's
// integrity check took the writable "/" for a jailbroken device.
// Build: $SIMCC -O1 -o rootvol.sim rootvol.c (build/linux-env.sh). Run: tests/arm64/run.sh tests/arm64/rootvol.sim
// Prints one line per check; "BAD" lines are differences. Exit status: the number of BAD lines.
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <unistd.h>

static int bad;

static void expect(const char* what, unsigned flags, int rdonly)
{
	int ok = (flags & MNT_ROOTFS) && !!(flags & MNT_RDONLY) == rdonly;
	printf("%s %s: flags 0x%x (want ROOTFS%s)\n", ok ? "ok " : "BAD", what, flags, rdonly ? "|RDONLY" : ", writable");
	bad += !ok;
}

static void path(const char* p, int rdonly)
{
	struct statfs s;
	if (statfs(p, &s) != 0) {
		printf("BAD statfs(%s) failed\n", p);
		bad++;
		return;
	}
	char what[256];
	snprintf(what, sizeof what, "statfs(%s) on \"%s\"", p, s.f_mntonname);
	expect(what, s.f_flags, rdonly);
}

int main(void)
{
	path("/", 1);
	path("/System", 1);
	path("/usr/lib", 1);
	path("/bin", 1);
	path("/private", 0);
	path("/private/var", 0);
	path("/var", 0);
	path("/tmp", 0);
	path("/etc", 0);
	path("/Library", 0);
	path("/Applications", 0);
	path("/System/Volumes/Data", 0);
	path("/usr/local", 0);

	struct statfs s;
	int fd = open("/", O_RDONLY);
	if (fd < 0 || fstatfs(fd, &s) != 0) {
		printf("BAD fstatfs(/) failed\n");
		bad++;
	} else
		expect("fstatfs(/)", s.f_flags, 1);
	if (fd >= 0)
		close(fd);

	int n = getfsstat(NULL, 0, MNT_NOWAIT);
	struct statfs* list = calloc(n + 4, sizeof *list);
	n = getfsstat(list, (n + 4) * sizeof *list, MNT_NOWAIT);
	int found = 0;
	for (int i = 0; i < n; i++) {
		if (strcmp(list[i].f_mntonname, "/") == 0) {
			expect("getfsstat entry \"/\"", list[i].f_flags, 1);
			found = 1;
		}
	}
	if (!found) {
		printf("BAD getfsstat has no \"/\" entry\n");
		bad++;
	}
	free(list);
	return bad;
}
