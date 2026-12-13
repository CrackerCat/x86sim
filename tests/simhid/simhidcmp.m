// tests/simhid: what a SimulatorHID.framework does with Indigo messages, recorded at its boundary with IOKit, so x86Sim's
// own (host/simhid) can be compared with Apple's (the user's Xcode.xip parts, ~/.local/share/x86sim/applesim) offline.
// A guest program (arm64 iOS simulator, built on Linux, run under Darling by tests/arm64/run.sh: no phone).
//
// It loads the framework given, rebinds the framework's imports of the IOKit / bootstrap calls that are its boundary
// (their __got slots) to recorders, creates its principal class as backboardd does (initUsingHIDService:error: with a
// stand-in event system), takes the port it registers at IndigoHIDRegistrationPort, sends it the touchscreen the host
// creates (as host/indigohid does) and then each case's message, and prints what came out:
//   add <service> {properties}         _IOHIDEventSystemAddService (a service connected)
//   remove <service>                   _IOHIDEventSystemRemoveService
//   event <service> <event>            _IOHIDServiceDispatchEvent (the IOHIDEvent with its children, every field)
//   client <event>                     IOHIDEventSystemClientDispatchEvent (an event no service took)
//   assert <text>                      an NSAssert the framework hit (Apple's aborts backboardd there)
//   gskb <attached> <country> <type>   GSEventSetHardwareKeyboardAttachedWithCountryCodeAndType
//   notify-register <name>             notify_register_dispatch (the darwin notifications it watches)
// Services are named by their properties (page/usage, display), not their addresses, so two frameworks compare.
//
// Usage: simhidcmp <SimulatorHID binary> <cases file>   (cases: "<name> <hex of the message from offset 0x18>" per
// line, tests/indigo/goldens.txt's format; a line "create-digitizers" sends the host's touchscreens, "sleep <s>" waits). Env as a phone's
// backboardd: SIMULATOR_MODEL_IDENTIFIER, SIMULATOR_CAPABILITIES, HOME.
#import <Foundation/Foundation.h>
#import <objc/runtime.h>
#import <objc/message.h>
#include <pthread.h>
#include <mach/mach.h>
#include <mach-o/dyld.h>
#include <mach-o/loader.h>
#include <dlfcn.h>
#include <sys/mman.h>
#include <unistd.h>
#include <stdatomic.h>
#include "../../host/indigohid/indigo.h"

typedef struct __IOHIDEvent* IOHIDEventRef;
extern uint32_t IOHIDEventGetType(IOHIDEventRef);
extern CFArrayRef IOHIDEventGetChildren(IOHIDEventRef);
extern CFIndex IOHIDEventGetIntegerValue(IOHIDEventRef, uint32_t field);
extern double IOHIDEventGetFloatValue(IOHIDEventRef, uint32_t field);
extern uint32_t IOHIDEventGetEventFlags(IOHIDEventRef);
extern uint16_t IOHIDEventGetPhase(IOHIDEventRef);
extern uint64_t IOHIDEventGetTimeStamp(IOHIDEventRef);
extern void IOHIDEventGetVendorDefinedData(IOHIDEventRef, uint8_t** data, CFIndex* length);

static FILE* out;
static atomic_int activity;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;

// ---- services: what the framework gave _IOHIDServiceCreateVirtual
typedef struct {
	CFTypeRef (*copyProperty)(void* target, void* refcon, CFStringRef key);
	void* target; void* refcon;
	CFDataRef handle;   // what we returned as the IOHIDServiceRef
	uint64_t id;
	char name[160];
} Svc;
static Svc svcs[64];
static int nsvcs;

static const char* const kKeys[] = { "PrimaryUsagePage", "PrimaryUsage", "DeviceUsagePairs", "Product", "Transport",
	"Built-In", "Authenticated", "DisplayIntegrated", "displayUUID", "VendorID", "ProductID", "PhysicalDeviceUniqueID",
	"GameControllerType", "PressCountTrackingEnabled", "PressCountUsagePairs", "PressCountDoublePressTimeout",
	"PressCountTriplePressTimeout", "Placement", "LocationID", "SupportsInk", "Manufacturer", "SerialNumber",
	"ReportInterval", "DeviceTypeHint", "UUID", "UUIDString", "hasDigitizer", "CountryCode", "KeyboardLanguage",
	"StandardType", "HIDVirtualDevice", "Hidden", "IOHIDEventServiceIsVirtual", "service", NULL };

static void describe(NSMutableString* s, id v) {
	if ([v isKindOfClass:[NSString class]]) [s appendFormat:@"\"%@\"", v];
	else if ([v isKindOfClass:[NSNumber class]]) {
		if (CFGetTypeID((CFTypeRef)v) == CFBooleanGetTypeID()) [s appendString:[v boolValue] ? @"true" : @"false"];
		else [s appendFormat:@"%@", v];
	} else if ([v isKindOfClass:[NSArray class]]) {
		[s appendString:@"["];
		BOOL first = YES;
		for (id e in v) { if (!first) [s appendString:@", "]; first = NO; describe(s, e); }
		[s appendString:@"]"];
	} else if ([v isKindOfClass:[NSDictionary class]]) {
		[s appendString:@"{"];
		BOOL first = YES;
		for (id k in [[v allKeys] sortedArrayUsingSelector:@selector(compare:)]) {
			if (!first) [s appendString:@", "]; first = NO;
			[s appendFormat:@"%@: ", k]; describe(s, v[k]);
		}
		[s appendString:@"}"];
	} else if (v) [s appendFormat:@"<%@>", [v class]];
}

static NSString* props_of(Svc* sv) {
	NSMutableString* s = [NSMutableString stringWithString:@"{"];
	BOOL first = YES;
	for (int i = 0; kKeys[i]; i++) {
		CFStringRef k = CFStringCreateWithCString(NULL, kKeys[i], kCFStringEncodingUTF8);
		CFTypeRef v = sv->copyProperty ? sv->copyProperty(sv->target, sv->refcon, k) : NULL;
		CFRelease(k);
		if (!v) continue;
		if (!first) [s appendString:@", "]; first = NO;
		[s appendFormat:@"%s: ", kKeys[i]];
		describe(s, (id)v);
		CFRelease(v);
	}
	[s appendString:@"}"];
	return s;
}

static long num_prop(Svc* sv, const char* key) {
	CFStringRef k = CFStringCreateWithCString(NULL, key, kCFStringEncodingUTF8);
	CFTypeRef v = sv->copyProperty ? sv->copyProperty(sv->target, sv->refcon, k) : NULL;
	CFRelease(k);
	long n = v && CFGetTypeID(v) == CFNumberGetTypeID() ? [(NSNumber*)v longValue] : -1;
	if (v) CFRelease(v);
	return n;
}

static Svc* svc_for(CFTypeRef h) {
	for (int i = 0; i < nsvcs; i++) if (svcs[i].handle == h) return &svcs[i];
	return NULL;
}

// a service's name: page/usage and the display it serves
static const char* svc_name(Svc* sv) {
	if (!sv) return "?";
	if (!sv->name[0]) {
		CFTypeRef d = NULL;
		if (sv->copyProperty) d = sv->copyProperty(sv->target, sv->refcon, CFSTR("displayUUID"));
		snprintf(sv->name, sizeof sv->name, "%lx/%lx%s%s", num_prop(sv, "PrimaryUsagePage"), num_prop(sv, "PrimaryUsage"),
			d ? "@" : "", d && CFGetTypeID(d) == CFStringGetTypeID() ? [(NSString*)d UTF8String] : "");
		if (d) CFRelease(d);
	}
	return sv->name;
}

// ---- events: type, every field of its type that is set, phase, flags, children
static void event_str(NSMutableString* s, IOHIDEventRef e) {
	uint32_t t = IOHIDEventGetType(e);
	[s appendFormat:@"(type %u", t];
	// a timestamp from the message (not one taken now, which differs every run)
	uint64_t ts = IOHIDEventGetTimeStamp(e);
	if (ts < (1ull << 40)) [s appendFormat:@" ts %llu", (unsigned long long)ts];
	uint32_t flags = IOHIDEventGetEventFlags(e);
	if (flags) [s appendFormat:@" flags 0x%x", flags];
	uint16_t ph = IOHIDEventGetPhase(e);
	if (ph) [s appendFormat:@" phase %u", ph];
	if (t == 1) {   // vendor defined: page, usage, version, data
		uint8_t* data = NULL; CFIndex len = 0;
		IOHIDEventGetVendorDefinedData(e, &data, &len);
		[s appendFormat:@" vendor %lx/%lx v%ld data ", IOHIDEventGetIntegerValue(e, (1 << 16) | 0),
			IOHIDEventGetIntegerValue(e, (1 << 16) | 1), IOHIDEventGetIntegerValue(e, (1 << 16) | 2)];
		for (CFIndex i = 0; i < len; i++) [s appendFormat:@"%02x", data[i]];
	} else {
		// the fields of this type: (type << 16) | n; integer and float views of each (IOHIDEventGet*Value returns 0 for
		// a field the type does not have)
		for (uint32_t n = 0; n < 40; n++) {
			uint32_t f = (t << 16) | n;
			CFIndex iv = IOHIDEventGetIntegerValue(e, f);
			double fv = IOHIDEventGetFloatValue(e, f);
			if (!iv && fv == 0) continue;
			if (fv == (double)iv) [s appendFormat:@" %u=%ld", n, iv];
			else [s appendFormat:@" %u=%ld/%.6g", n, iv, fv];
		}
	}
	CFArrayRef ch = IOHIDEventGetChildren(e);
	for (CFIndex i = 0; ch && i < CFArrayGetCount(ch); i++) {
		[s appendString:@" "];
		event_str(s, (IOHIDEventRef)CFArrayGetValueAtIndex(ch, i));
	}
	[s appendString:@")"];
}

static void emit(NSString* line) {
	pthread_mutex_lock(&mu);
	fprintf(out, "%s\n", [line UTF8String]);
	fflush(out);
	pthread_mutex_unlock(&mu);
	atomic_fetch_add(&activity, 1);
}

// ---- the recorders
static uint64_t next_handle = 1;
static CFTypeRef r_CreateVirtual(CFAllocatorRef a, uint64_t id, const void* cb, void* target, void* refcon) {
	pthread_mutex_lock(&mu);
	Svc* sv = &svcs[nsvcs++];
	memset(sv, 0, sizeof *sv);
	// two layouts: Apple's (open, close, copyProperty, ...) and the versioned one (version 2, open, close, copyProperty)
	const uint64_t* p = cb;
	sv->copyProperty = (void*)(p[0] == 2 ? p[3] : p[2]);
	sv->target = target; sv->refcon = refcon; sv->id = id;
	uint64_t h = next_handle++;
	sv->handle = CFDataCreate(NULL, (const UInt8*)&h, sizeof h);
	CFTypeRef r = sv->handle;
	pthread_mutex_unlock(&mu);
	CFRetain(r);   // ours and the framework's reference
	return r;
}
static void r_AddService(CFTypeRef sys, CFTypeRef s) {
	Svc* sv = svc_for(s);
	emit([NSString stringWithFormat:@"add %s id 0x%llx %@", svc_name(sv), sv ? (unsigned long long)sv->id : 0ull, sv ? props_of(sv) : @"?"]);
}
static void r_RemoveService(CFTypeRef sys, CFTypeRef s) { emit([NSString stringWithFormat:@"remove %s", svc_name(svc_for(s))]); }
static atomic_int sentinels;   // sentinel keys seen (see settle)
static void r_DispatchEvent(CFTypeRef s, IOHIDEventRef e) {
	if (IOHIDEventGetType(e) == 3 && IOHIDEventGetIntegerValue(e, (3 << 16) | 1) == 0xfefe) { atomic_fetch_add(&sentinels, 1); return; }
	NSMutableString* m = [NSMutableString stringWithFormat:@"event %s ", svc_name(svc_for(s))];
	event_str(m, e);
	emit(m);
}
static CFTypeRef r_ClientCreate(CFAllocatorRef a) { return CFDataCreate(NULL, (const UInt8*)"client", 6); }
static void r_ClientDispatch(CFTypeRef c, IOHIDEventRef e) {
	NSMutableString* m = [NSMutableString stringWithString:@"client "];
	event_str(m, e);
	emit(m);
}
static uint64_t r_GetSenderID(CFTypeRef s) { Svc* sv = svc_for(s); return sv ? sv->id : 0; }
static void r_ServiceTerminate(CFTypeRef s) { emit([NSString stringWithFormat:@"terminate %s", svc_name(svc_for(s))]); }
static void r_GSKeyboard(Boolean attached, uint8_t country, uint32_t type) {
	emit([NSString stringWithFormat:@"gskb %d %u %u", attached, country, type]);
}
// darwin notifications the framework watches: recorded, with a token whose state reads 0 (a framework that takes its
// own lock again from the first callout hangs here as it would in backboardd)
static uint32_t r_notify_register_dispatch(const char* name, int* token, void* queue, void* handler) {
	static int next = 0x5000;
	*token = next++;
	emit([NSString stringWithFormat:@"notify-register %s", name]);
	return 0;
}
static uint32_t r_notify_get_state(int token, uint64_t* state) { *state = 0; return 0; }
static mach_port_t reg_port;   // our IndigoHIDRegistrationPort
static kern_return_t r_bootstrap_look_up(mach_port_t bp, const char* name, mach_port_t* p) {
	if (!strcmp(name, "IndigoHIDRegistrationPort")) {
		mach_port_insert_right(mach_task_self(), reg_port, reg_port, MACH_MSG_TYPE_MAKE_SEND);
		*p = reg_port;
		return KERN_SUCCESS;
	}
	return 1102;   // BOOTSTRAP_UNKNOWN_SERVICE: no upstream, no other host service here
}

// dlsym from the framework: the recorder for a function it looks up at run time
static void* (*real_dlsym)(void*, const char*);
static void* map_sym(void* p);
static void* r_dlsym(void* h, const char* name) { return map_sym(real_dlsym(h, name)); }

// the framework's import slots of these functions (its __got and lazy pointers) now point at the recorders
static void** map_from;
static struct { const char* sym; void* to; }* map_to;
static int map_n;
static void* map_sym(void* p) {
	for (int i = 0; p && i < map_n; i++) if (map_from[i] == p) return map_to[i].to;
	return p;
}
static void rebind(const char* path) {
	static struct { const char* sym; void* to; } map[] = {
		{ "_IOHIDServiceCreateVirtual", r_CreateVirtual }, { "_IOHIDEventSystemAddService", r_AddService },
		{ "_IOHIDEventSystemRemoveService", r_RemoveService }, { "_IOHIDServiceDispatchEvent", r_DispatchEvent },
		{ "IOHIDEventSystemClientCreate", r_ClientCreate }, { "IOHIDEventSystemClientDispatchEvent", r_ClientDispatch },
		{ "_IOHIDServiceGetSenderID", r_GetSenderID }, { "_IOHIDServiceTerminate", r_ServiceTerminate },
		{ "GSEventSetHardwareKeyboardAttachedWithCountryCodeAndType", r_GSKeyboard },
		{ "bootstrap_look_up", r_bootstrap_look_up }, { "notify_register_dispatch", r_notify_register_dispatch },
		{ "notify_get_state", r_notify_get_state }, { "dlsym", r_dlsym },
	};
	const int n = sizeof map / sizeof map[0];
	static void* from[16];
	for (int i = 0; i < n; i++) from[i] = dlsym(RTLD_DEFAULT, map[i].sym);
	real_dlsym = from[n - 1];
	map_from = from; map_to = (void*)map; map_n = n - 1;
	for (uint32_t im = 0; im < _dyld_image_count(); im++) {
		const char* nm = _dyld_get_image_name(im);
		if (!nm || !strstr(nm, path)) continue;
		const struct mach_header_64* h = (const void*)_dyld_get_image_header(im);
		intptr_t slide = _dyld_get_image_vmaddr_slide(im);
		const uint8_t* lc = (const uint8_t*)(h + 1);
		int patched = 0;
		for (uint32_t c = 0; c < h->ncmds; c++, lc += ((const struct load_command*)lc)->cmdsize) {
			const struct segment_command_64* seg = (const void*)lc;
			if (seg->cmd != LC_SEGMENT_64) continue;
			const struct section_64* sec = (const void*)(seg + 1);
			for (uint32_t k = 0; k < seg->nsects; k++, sec++) {
				if (strcmp(sec->sectname, "__got") && strcmp(sec->sectname, "__auth_got") && strcmp(sec->sectname, "__la_symbol_ptr"))
					continue;
				void** slot = (void**)(sec->addr + slide);
				size_t cnt = sec->size / sizeof(void*);
				uintptr_t pg = (uintptr_t)slot & ~(uintptr_t)(getpagesize() - 1);
				mprotect((void*)pg, (uintptr_t)(slot + cnt) - pg, PROT_READ | PROT_WRITE);
				for (size_t j = 0; j < cnt; j++)
					for (int i = 0; i < n; i++)
						if (from[i] && slot[j] == from[i]) { slot[j] = map[i].to; patched++; }
			}
		}
		fprintf(stderr, "simhidcmp: %d import slots of %s rebound\n", patched, nm);
		return;
	}
	fprintf(stderr, "simhidcmp: %s not loaded\n", path);
	exit(2);
}

// NSAssert in the framework: recorded, not thrown (Apple's aborts backboardd there)
static void r_assert(id self, SEL sel, NSString* fn, NSString* file, NSInteger line, NSString* fmt, ...) {
	va_list ap; va_start(ap, fmt);
	NSString* d = [[NSString alloc] initWithFormat:fmt arguments:ap];
	va_end(ap);
	emit([NSString stringWithFormat:@"assert %@", d]);
}
static void r_assert_m(id self, SEL sel, SEL m, id obj, NSString* file, NSInteger line, NSString* fmt, ...) {
	va_list ap; va_start(ap, fmt);
	NSString* d = [[NSString alloc] initWithFormat:fmt arguments:ap];
	va_end(ap);
	emit([NSString stringWithFormat:@"assert %@", d]);
}

// wait until the framework handled every message sent: a sentinel after them (a key of usage 0xfefe on the keyboard,
// which every platform has) comes out last, as the framework takes messages one at a time in order
static mach_port_t hid_port;
static void send_raw(uint8_t* m) {
	mach_msg_header_t* h = (mach_msg_header_t*)m;
	h->msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0);
	h->msgh_size = ind_size(m);
	h->msgh_remote_port = hid_port;
	h->msgh_local_port = MACH_PORT_NULL;
	h->msgh_id = 0;
	kern_return_t kr = mach_msg(h, MACH_SEND_MSG | MACH_SEND_TIMEOUT, h->msgh_size, 0, MACH_PORT_NULL, 2000, MACH_PORT_NULL);
	if (kr) fprintf(stderr, "simhidcmp: send 0x%x\n", kr);
	free(m);
}
static void settle(void) {
	const int want = atomic_load(&sentinels) + 1;
	send_raw(ind_key(0xfefe, 2, 3, 0));
	for (int i = 0; i < 3000 && atomic_load(&sentinels) < want; i++) usleep(10000);
	if (atomic_load(&sentinels) < want) {   // the framework stopped taking messages: no input from here on
		fprintf(stderr, "simhidcmp: no sentinel after 30 s\n");
		fprintf(out, "== hung\n");
		fflush(out);
		_exit(3);
	}
}

static void send_msg(uint8_t* m) {
	send_raw(m);
	settle();
}

int main(int argc, char** argv) {
	// leading KEY=VALUE arguments: the environment (tests/arm64/run.sh passes a fixed one)
	// libmalloc reads its settings (MallocScribble: freed memory filled with 0x55, so a use after free shows) at start:
	// given as arguments, the program starts again with them in its environment
	for (int i = 1; i < argc && strchr(argv[i], '=') && argv[i][0] != '/'; i++)
		if (!strncmp(argv[i], "Malloc", 6) && !getenv("SIMHIDCMP_REEXEC")) {
			for (int k = 1; k < argc && strchr(argv[k], '=') && argv[k][0] != '/'; k++) putenv(argv[k]);
			setenv("SIMHIDCMP_REEXEC", "1", 1);
			execv(argv[0], argv);
			perror("simhidcmp: exec");
		}
	while (argc > 1 && strchr(argv[1], '=') && argv[1][0] != '/') { putenv(argv[1]); argv++; argc--; }
	if (argc < 3) { fprintf(stderr, "usage: simhidcmp [KEY=VALUE...] <SimulatorHID binary> <cases>\n"); return 2; }
	out = stdout;
	@autoreleasepool {
		Method am = class_getInstanceMethod([NSAssertionHandler class], @selector(handleFailureInFunction:file:lineNumber:description:));
		method_setImplementation(am, (IMP)r_assert);
		am = class_getInstanceMethod([NSAssertionHandler class], @selector(handleFailureInMethod:object:file:lineNumber:description:));
		method_setImplementation(am, (IMP)r_assert_m);
		mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &reg_port);
		// what the frameworks look up at run time is loaded first, so its recorders can be found (GraphicsServices)
		dlopen("/System/Library/PrivateFrameworks/GraphicsServices.framework/GraphicsServices", RTLD_NOW);
		void* h = dlopen(argv[1], RTLD_NOW);
		if (!h) { fprintf(stderr, "simhidcmp: %s\n", dlerror()); return 2; }
		rebind(argv[1]);
		NSString* fw = [[@(argv[1]) stringByDeletingLastPathComponent] copy];
		Class c = [[NSBundle bundleWithPath:fw] principalClass] ?: objc_getClass("SimHIDSystem");
		CFDataRef sys = CFDataCreate(NULL, (const UInt8*)"system", 6);
		NSError* err = nil;
		id mgr = ((id (*)(id, SEL, CFTypeRef, NSError**))objc_msgSend)([c alloc], sel_registerName("initUsingHIDService:error:"), sys, &err);
		if (!mgr) { fprintf(stderr, "simhidcmp: init failed: %s\n", [[err description] UTF8String]); return 1; }
		// the registration: a message to IndigoHIDRegistrationPort carrying a send right to its port
		struct { mach_msg_header_t h; uint8_t body[256]; mach_msg_trailer_t t; } msg;
		memset(&msg, 0, sizeof msg);
		kern_return_t kr = mach_msg(&msg.h, MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, sizeof msg, reg_port, 10000, MACH_PORT_NULL);
		if (kr || !msg.h.msgh_remote_port) { fprintf(stderr, "simhidcmp: no registration (0x%x)\n", kr); return 1; }
		hid_port = msg.h.msgh_remote_port;
		fprintf(out, "registered bits 0x%x size %u id %d\n", msg.h.msgh_bits & ~MACH_MSGH_BITS_COMPLEX, msg.h.msgh_size, msg.h.msgh_id);
		settle();
		FILE* f = fopen(argv[2], "r");
		if (!f) { perror(argv[2]); return 2; }
		char line[8192];
		while (fgets(line, sizeof line, f)) {
			line[strcspn(line, "\r\n")] = 0;
			if (!*line || *line == '#') continue;
			char* sp = strchr(line, ' ');
			unsigned secs;
			if (sscanf(line, "sleep %u", &secs) == 1) {   // time passing (a removed service is freed 10 s later)
				fprintf(out, "== %s\n", line);
				sleep(secs);
				settle();
				continue;
			}
			if (!strcmp(line, "create-digitizers")) {
				// as host/indigohid's create_digitizers: the main display built in, a second integrated one not
				fprintf(out, "== create-digitizers\n");
				send_msg(ind_create_digitizer(0x40000001, 1, "x86Sim-main-display"));
				if (getenv("SIMHIDCMP_INNER")) send_msg(ind_create_digitizer(0x40000003, 0, "x86Sim-display-3"));
				continue;
			}
			if (!sp) continue;
			*sp = 0;
			const char* hex = sp + 1;
			size_t len = strlen(hex) / 2;
			if (len < 8) continue;
			uint8_t* m = calloc(1, 0x18 + len + 0xa0);
			for (size_t i = 0; i < len; i++) sscanf(hex + 2 * i, "%2hhx", &m[0x18 + i]);
			fprintf(out, "== %s\n", line);
			fflush(out);
			send_msg(m);
		}
		fprintf(out, "== end\n");
	}
	return 0;
}
