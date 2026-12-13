// tests/simhid: the Indigo messages simhidcmp sends a SimulatorHID beyond tests/indigo's goldens (SimulatorKit's own
// bytes, sent first): every button code, the host's service operations followed by events for those services, the
// payload types and fields the goldens do not reach (digitizer radii, a hand collection, parents, timestamps, the
// game controller's limits, visionOS look and pinch and pose, other event types), per platform. Built with the host
// compiler on Linux; prints "<case> <hex from offset 0x18>" lines (and "create-digitizers") like goldens.txt.
//   cases <ios|tvos|watchos|xros>
#include <stdio.h>
#include <math.h>
#include "../../host/indigohid/indigo.h"

static void dump(const char* name, uint8_t* m) {
	if (!m) return;
	uint32_t size = ind_size(m);
	printf("%s ", name);
	for (uint32_t i = 0x18; i < size; i++) printf("%02x", m[i]);
	printf("\n");
	free(m);
}
static void dumpf(uint8_t* m, const char* fmt, ...) __attribute__((format(printf, 2, 3)));
#include <stdarg.h>
static void dumpf(uint8_t* m, const char* fmt, ...) {
	char n[96];
	va_list ap; va_start(ap, fmt); vsnprintf(n, sizeof n, fmt, ap); va_end(ap);
	dump(n, m);
}

// one payload of type t with the target at its place and the rest given by the caller
static uint8_t* one(uint32_t type, uint64_t ns) {
	uint8_t* m = ind_new(1);
	ind_u32(m, 0x20, type);
	ind_stamp(m, 0x20, ns);
	return m;
}

// visionOS look and pinch, as host/indigohid's paloma_send builds it
static uint8_t* paloma(int hands, int pinchL, int pinchR, uint16_t phL, uint16_t phR) {
	uint8_t* m = ind_new(1);
	unsigned p = 0x20;
	ind_u32(m, p, 1); ind_stamp(m, p, 5000);
	ind_u32(m, p + 0xc, 2);
	ind_u32(m, p + 0x10, 302);
	ind_u32(m, p + 0x14, 3); ind_u8(m, p + 0x18, pinchL); ind_u8(m, p + 0x19, 2); ind_u8(m, p + 0x1a, 0);
	ind_u32(m, p + 0x1b, 3); ind_u8(m, p + 0x1f, pinchR); ind_u8(m, p + 0x20, 1); ind_u8(m, p + 0x21, 0);
	ind_u8(m, p + 0x22, hands ? 0 : 1);
	ind_u16(m, p + 0x23, phL); ind_u16(m, p + 0x25, phR);
	const float o[3] = { 0.5f, 1.25f, -0.25f }, d[3] = { 0.1f, -0.2f, -1 };
	memcpy(m + p + 0x27, o, 12); memcpy(m + p + 0x37, d, 12);
	const float tl[3] = { -0.15f, -0.35f, -0.35f }, tr[3] = { 0.15f, -0.3f, -0.35f }, ql[4] = { 0.1f, 0.2f, 0.3f, 0.9f },
		qr[4] = { -0.1f, 0, 0.25f, 0.95f };
	memcpy(m + p + 0x47, tl, 12); memcpy(m + p + 0x57, ql, 16);
	memcpy(m + p + 0x67, tr, 12); memcpy(m + p + 0x77, qr, 16);
	return m;
}

// Malformed messages (x86Sim's own only: Apple's hangs or ends backboardd on most of them), each followed by a check
// that input still works; test_simhid.py says what each case must give.
static uint8_t* digitizer(unsigned count, uint32_t target) {
	uint8_t* m = ind_new(count);
	for (unsigned i = 0; i < count; i++) {
		unsigned o = 0x20 + i * IND_PAYLOAD;
		ind_u32(m, o, IND_T_DIGITIZER); ind_stamp(m, o, 1000 + i);
		ind_u32(m, o + 0x10, i); ind_u32(m, o + 0x14, 2 + i); ind_u32(m, o + 0x18, 3);
		ind_f64(m, o + 0x1c, 0.5); ind_f64(m, o + 0x24, 0.5);
		ind_u32(m, o + 0x44, 1); ind_u32(m, o + 0x48, 1);
		ind_u32(m, o + 0x4c, target); ind_u32(m, o + 0x50, 1); ind_u32(m, o + 0x54, i ? 2 : 3);
		m[o + 0x90] = 0xff;
	}
	return m;
}
static void malformed(int tv) {
	if (!tv) puts("create-digitizers");
	// a payload whose parent is itself (Apple's: IOHIDEventAppendEvent(e, e) never returns: no input after it)
	uint8_t* m = digitizer(2, 0x32); m[0x20 + IND_PAYLOAD + 0x90] = 1;
	dump("bad_self_parent", m);
	// the trackpad's frame: payload 0 is a child too, naming itself
	m = digitizer(2, 0x35); m[0x20 + 0x90] = 0;
	dump("bad_self_parent_trackpad", m);
	// a parent that comes later, and a payload naming the one that was left without a parent
	m = digitizer(3, 0x32); m[0x20 + IND_PAYLOAD + 0x90] = 2; m[0x20 + 2 * IND_PAYLOAD + 0x90] = 1;
	dump("bad_forward_parent", m);
	m = digitizer(3, 0x32); m[0x20 + IND_PAYLOAD + 0x90] = 0xfe;
	dump("bad_parent_out_of_range", m);
	// look and pinch with a hand's data length far past the payload, to the selection stream (301: every platform)
	{
		uint8_t* p = ind_new(1);
		ind_u32(p, 0x20, 1); ind_stamp(p, 0x20, 5000); ind_u32(p, 0x30, 301);
		ind_u32(p, 0x34, 0xffffffffu); ind_u32(p, 0x3b, 0x7fffffffu);
		dump("bad_hand_length", p);
	}
	// payloads shorter than the event's fields: the rest reads 0
	m = digitizer(2, tv ? 100 : 0x32); ind_u32(m, 0x18, 0x40);
	dump("bad_short_payloads", m);
	// the host removing the built-in touchscreen, a touch to 0x32 once it is freed, then the touchscreen back
	if (!tv) {
		dump("remove_builtin", ind_service(2, 0x40000001));
		puts("sleep 11");
		struct ind_touch_state st = { 0 };
		const double p[2] = { 0.5, 0.5 };
		dump("touch_after_remove", ind_touch(&st, p, NULL, IND_TGT_TOUCH, IND_NS_LDOWN, 1, 1, 0, 0));
		puts("create-digitizers");
		dump("touch_after_recreate", ind_touch(&st, p, NULL, IND_TGT_TOUCH, IND_NS_LUP, 1, 1, 0, 100000000));
	}
	// removes of fixed services (the keyboard, the buttons, the game controller), then a key
	dump("remove_keyboard", ({ uint8_t* r = ind_service(2, 100); r; }));
	dump("remove_keyboard_as_mouse", ind_service(6, 100));
	dump("remove_buttons_as_trackpad", ind_service(4, tv ? 21 : 51));
	dump("remove_gamepad", ind_service(8, 11));
	puts("sleep 11");
	dump("key_after_removes", ind_key(4, 1, 3, 0));
	dump("key_after_removes_up", ind_key(4, 2, 3, 0));
}

int main(int argc, char** argv) {
	const char* plat = argc > 1 ? argv[1] : "ios";
	if (argc > 2 && !strcmp(argv[2], "--malformed")) { malformed(!strcmp(plat, "tvos")); return 0; }
	const int tv = !strcmp(plat, "tvos"), watch = !strcmp(plat, "watchos"), ios = !strcmp(plat, "ios"), xr = !strcmp(plat, "xros");
	const uint32_t buttons = tv ? 21 : 0x33;
	uint64_t ns = 1000000;

	// every button code SimulatorKit has, and one nobody has
	static const uint32_t codes[] = { 0, 1, 0x190, 0x191, 0x192, 0x193, 0x194, 0x195, 0x196, 0x197, 500, 0x3f0, 0x3f2, 2000,
		2001, 2002, 3000, 3001, 3002, 7 };
	for (size_t i = 0; i < sizeof codes / sizeof codes[0]; i++) {
		dumpf(ind_button(codes[i], 1, buttons, ns), "code_%u_down", codes[i]);
		dumpf(ind_button(codes[i], 2, buttons, ns), "code_%u_up", codes[i]);
	}
	if (tv) dump("code_0_remote2", ind_button(0, 1, 24, ns));
	dump("usage_c_e2", ind_hid(buttons, 0xc, 0xe2, 1, ns));
	dump("usage_ff01_200", ind_hid(buttons, 0xff01, 0x200, 1, ns));
	// keys: another page on the keyboard, the host keyboard's type (0xcc..0xce set GraphicsServices' attached state)
	dump("key_page_c_1ae", ind_hid(IND_TGT_KEYBOARD, 0xc, 0x1ae, 1, ns));
	dump("key_type_cd", ind_key(4, 1, 0xcd, ns));
	dump("key_type_cd_again", ind_key(4, 2, 0xcd, ns));
	dump("key_type_ce", ind_key(5, 1, 0xce, ns));
	dump("key_type_3", ind_key(5, 2, 3, ns));
	dump("key_opts", ({ uint8_t* m = ind_key(6, 1, 3, 77); ind_u32(m, 0x2c, 0x10000); m; }));
	// timestamps: ns with the flag become mach ticks; without it the value is taken as it is
	dump("key_ts_flag", ind_key(4, 1, 3, 123456789));
	dump("key_ts_noflag", ({ uint8_t* m = ind_key(4, 2, 3, 0); ind_u64(m, 0x24, 987654321); m; }));

	// the game controller: limits, NaN, saturation
	{
		const double v[16] = { 1, 0, 0.5, 0, 1, 1, 0, 0, 0.25, 0.75, 1, 0, -1, 1, 40000, -40000 };
		dump("gamepad_limits", ind_gamepad(v, ns));
		double w[16] = { 0 };
		w[3] = NAN; w[13] = -0.000001;
		dump("gamepad_nan", ind_gamepad(w, ns));
	}

	// digitizer fields the touch messages do not reach: radii and quality, a hand collection, not display integrated
	if (!tv) {
		puts("create-digitizers");
		uint8_t* m = ind_new(2);
		ind_u32(m, 0x20, IND_T_DIGITIZER); ind_stamp(m, 0x20, ns);
		ind_u32(m, 0x2c, 0x80000); ind_u32(m, 0x30, 7); ind_u32(m, 0x34, 9); ind_u32(m, 0x38, 0x23);
		ind_f64(m, 0x3c, 0.1); ind_f64(m, 0x44, 0.2); ind_f64(m, 0x4c, 0.3); ind_f64(m, 0x54, 0.4); ind_f64(m, 0x5c, 0.5);
		ind_u32(m, 0x64, 1); ind_u32(m, 0x68, 1); ind_u32(m, 0x6c, 0x32); ind_u32(m, 0x70, 0); ind_u32(m, 0x74, 3);
		ind_f64(m, 0x78, 0.6); ind_f64(m, 0x80, 0.7); ind_f64(m, 0x88, 0.8); ind_f64(m, 0x90, 6.5); ind_f64(m, 0x98, 5.5);
		ind_u32(m, 0xa0, 42);
		memcpy(m + 0xc0, m + 0x20, IND_PAYLOAD);
		ind_u32(m, 0xd0, 1); ind_u32(m, 0xd4, 4); ind_u32(m, 0x110, 1); ind_u32(m, 0x114, 2); ind_f64(m, 0x130, 0);
		dump("digitizer_fields", m);
		// three levels: a hand, a finger under it, a vendor event under the finger; and a payload to the top (-1)
		m = ind_new(4);
		for (int i = 0; i < 4; i++) {
			unsigned o = 0x20 + i * IND_PAYLOAD;
			ind_u32(m, o, i == 2 ? 1 : IND_T_DIGITIZER); ind_stamp(m, o, ns + i);
			ind_u32(m, o + 0x18, 3); ind_u32(m, o + 0x4c, 0x32); ind_u32(m, o + 0x54, i ? 2 : 3); ind_u32(m, o + 0x50, 1);
			ind_u32(m, o + 0x10, i == 2 ? 4 : (uint32_t)i);
		}
		m[0x20 + 1 * IND_PAYLOAD + 0x90] = 0;
		m[0x20 + 2 * IND_PAYLOAD + 0x90] = 1;
		m[0x20 + 3 * IND_PAYLOAD + 0x90] = 0xff;
		dump("digitizer_parents", m);
		// a scroll child with flag bit 16 is left out
		m = ind_new(2);
		ind_u32(m, 0x20, IND_T_DIGITIZER); ind_stamp(m, 0x20, ns); ind_u32(m, 0x6c, 0x32); ind_u32(m, 0x74, 3); ind_u32(m, 0x70, 1);
		ind_u32(m, 0xc0, IND_T_SCROLL); ind_stamp(m, 0xc0, ns); ind_u32(m, 0xcc, 0x10000); ind_f64(m, 0xdc, 2);
		dump("digitizer_scroll_child_dropped", m);
		// a second display's touchscreen, a touch on it, and gone again
		dump("inner_create", ind_create_digitizer(0x40000003, 0, "x86Sim-display-3"));
		{
			struct ind_touch_state st = { 0 };
			const double p[2] = { 0.4, 0.6 };
			dump("inner_touch_down", ind_touch(&st, p, NULL, 0x40000003, IND_NS_LDOWN, 1, 1, 0, 0));
			dump("inner_touch_up", ind_touch(&st, p, NULL, 0x40000003, IND_NS_LUP, 1, 1, 0, 100000000));
		}
		dump("inner_remove", ({ uint8_t* r = ind_service(2, 0x40000003); r; }));
		dump("purple_create", ind_create_digitizer(0x40000005, 0, "PurpleMain"));
	}

	// the mouse (iPad's pointer capture, the Vision Pro's pointer): created, moved, clicked, scrolled, removed
	dump("mouse_create", ind_service(5, IND_TGT_MOUSE));
	{
		struct ind_child ch[2] = { { 'b', 0, 0, 0, 1, 1, 1 }, { 'p', 3, -4, 0, 1, 0, 0 } };
		dump("mouse_click_move", ind_pointer_event(3, -4, 0, 1, ch, 2, IND_TGT_MOUSE, ns));
		struct ind_child c1[1] = { { 'p', 0.25, 0.75, 0, 0, 0, 0 } };
		uint8_t* m = ind_pointer_event(0.25, 0.75, 0, 0, c1, 1, IND_TGT_MOUSE, ns);
		ind_u32(m, 0x2c, 1); ind_u32(m, 0xcc, 1);
		dump("mouse_absolute", m);
		for (int ph = 1; ph <= 4; ph *= 2) dumpf(ind_scroll_event(0, ph == 2 ? -12.5 : 0, 0, (uint32_t)ph << 24, (uint32_t)ph, 0, IND_TGT_MOUSE, ns), "mouse_scroll_phase%d", ph);
		dump("mouse_scroll_momentum", ind_scroll_event(1, 2, 0, 0, 0, 3, IND_TGT_MOUSE, ns));
		dump("mouse_scroll_plain", ind_scroll(8, 1, 2, 3, IND_TGT_MOUSE, ns));
		dump("mouse_scroll_as_mouse", ind_scroll(0x10, 1, 2, 3, IND_TGT_MOUSE, ns));
	}
	dump("mouse_create_again", ind_service(5, IND_TGT_MOUSE));
	dump("mouse_remove", ind_service(6, IND_TGT_MOUSE));
	// the trackpad (Simulate Trackpad): created, a hover, a frame with a pointer payload, removed
	dump("trackpad_create", ind_service(3, IND_TGT_POINTER));
	dump("trackpad_hover", ind_trackpad_move(0.3, 0.4, IND_TGT_POINTER, ns));
	{
		uint8_t* m = ind_new(3);
		uint8_t* t = ind_trackpad_move(0.5, 0.5, IND_TGT_POINTER, ns);
		memcpy(m + 0x20, t + 0x20, 2 * IND_PAYLOAD);
		free(t);
		unsigned o = 0x20 + 2 * IND_PAYLOAD;
		ind_u32(m, o, IND_T_POINTER); ind_stamp(m, o, ns);
		ind_f64(m, o + 0x10, 1.5); ind_f64(m, o + 0x18, -2.5); ind_f64(m, o + 0x20, 0); ind_u32(m, o + 0x28, 1); ind_u32(m, o + 0x2c, 0x35);
		m[o + 0x90] = 0xff;
		dump("trackpad_frame_pointer", m);
	}
	dump("trackpad_remove", ind_service(4, IND_TGT_POINTER));
	if (ios) {
		dump("carplay_create", ({ uint8_t* m = ind_service(7, 0x40000010); ind_u8(m, 0x44, 1); m; }));
		dump("carplay_remove", ind_service(8, 0x40000010));
		dump("carplay_create_nodigitizer", ind_service(7, 0x40000011));
		dump("carplay_remove_nodigitizer", ind_service(8, 0x40000011));
	}

	// other payload types: no service takes them (the event system's client does)
	{
		static const uint32_t types[] = { 4, 5, 7, 9, 0x17, 0x20, 3, 0x30 };
		for (size_t i = 0; i < sizeof types / sizeof types[0]; i++) {
			uint8_t* m = one(types[i], ns);
			ind_u32(m, 0x2c, 0x20); ind_u32(m, 0x30, 5); ind_u32(m, 0x34, 0x00030002);
			ind_f64(m, 0x38, 0.5); ind_f64(m, 0x40, -1.5); ind_f64(m, 0x48, 2.25); ind_u32(m, 0x3c, 6);
			dumpf(m, "type_%u", types[i]);
		}
	}

	// visionOS natural input (sent on every platform: the Manipulator / PalomaPose services are everywhere)
	dump("paloma_hands", paloma(1, 0, 1, 1, 2));
	dump("paloma_gaze_only", paloma(0, 0, 0, 0, 0));
	{
		uint8_t* m = one(1, 7000);
		ind_u32(m, 0x2c, 4); ind_u32(m, 0x30, 300);
		const float pos[3] = { 1, 2, 3 }, q[4] = { 0.5f, 0.5f, 0.5f, 0.5f };
		memcpy(m + 0x20 + 0x34, pos, 12); memcpy(m + 0x20 + 0x44, q, 16);
		dump("paloma_pose", m);
	}
	if (watch) {
		dump("crown_again", ind_crown_like(-2, IND_TGT_CROWN, ns));
		dump("watch_gesture_2", ind_watch_gesture(2, ns));
	}
	if (tv) {
		uint8_t* m = one(1, ns);
		ind_u32(m, 0x30, 16); ind_u32(m, 0x34, 0x01020304);
		dump("tv_motion", m);
	}
	if (xr) dump("dial_again", ind_crown_like(1, IND_TGT_DIAL, ns));
	// last: the built-in touchscreen removed (a touch after it would hit a disconnected service)
	if (!tv) dump("main_remove", ind_service(2, 0x40000001));
	return 0;
}
