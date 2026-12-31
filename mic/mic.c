// A microphone that hears nothing. Some apps won't let anybody take a call on a Mac without a microphone, not
// even only to listen. This one stands in for it: macOS lists it like any other, and what comes from it is as
// quiet as an empty room. It takes nothing in, keeps nothing and sends nothing.
//
// macOS's sound system loads it from /Library/Audio/Plug-Ins/HAL. The shapes below are those of Apple's
// AudioServerPlugIn.h, written out because this is built without Apple's own headers.

typedef unsigned char u8;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef int i32;
typedef double f64;
typedef float f32;
typedef const void *CF;

typedef struct { u8 b[16]; } Uuid;
typedef struct { u32 what, scope, element; } Address;
typedef struct { f64 rate; u32 kind, flags, packet_bytes, packet_frames, frame_bytes, channels, bits, reserved; } Format;
typedef struct { f64 low, high; } Range;
typedef struct { Format form; Range rate; } Ranged;
typedef struct { u32 label, flags; f32 at[3]; } ChannelIs;
typedef struct { u32 tag, map, n; ChannelIs one; } Layout;

extern CF CFStringCreateWithCString(CF, const char *, u32);
extern u8 CFEqual(CF, CF);
extern void CFRelease(CF);
extern u64 mach_absolute_time(void);
extern i32 mach_timebase_info(u32 *);

#define CODE(a, b, c, d) ((u32)(a) << 24 | (u32)(b) << 16 | (u32)(c) << 8 | (u32)(d))
enum {
	PLUGIN = 1, DEVICE = 2, STREAM = 3,
	OK = 0,
	NO_OBJECT = CODE('!', 'o', 'b', 'j'),
	NO_PROPERTY = CODE('w', 'h', 'o', '?'),
	BAD_SIZE = CODE('!', 's', 'i', 'z'),
	BAD_FORM = CODE('!', 'd', 'a', 't'),
	BAD_CALL = CODE('n', 'o', 'p', 'e'),
	UNSUPPORTED = CODE('u', 'n', 'o', 'p'),
	GLOBAL = CODE('g', 'l', 'o', 'b'), INPUT = CODE('i', 'n', 'p', 't'), OUTPUT = CODE('o', 'u', 't', 'p'),
	ANY = CODE('*', '*', '*', '*'),
	READ = CODE('r', 'e', 'a', 'd'),
	RATE = 48000,
	// So many samples pass between two marks on the clock.
	PERIOD = 19200,
};
#define NAME "Myna Silent Mic"
#define MAKER "Myna"
#define UID "app.myna.mic"

typedef struct Face Face;
typedef Face **Me;
struct Face {
	void *reserved;
	i32 (*query)(void *, Uuid, void **);
	u32 (*add)(void *);
	u32 (*release)(void *);
	i32 (*initialize)(Me, void *);
	i32 (*create_device)(Me, CF, const void *, u32 *);
	i32 (*destroy_device)(Me, u32);
	i32 (*add_client)(Me, u32, const void *);
	i32 (*remove_client)(Me, u32, const void *);
	i32 (*perform_change)(Me, u32, u64, void *);
	i32 (*abort_change)(Me, u32, u64, void *);
	u8 (*has)(Me, u32, i32, const Address *);
	i32 (*settable)(Me, u32, i32, const Address *, u8 *);
	i32 (*size)(Me, u32, i32, const Address *, u32, const void *, u32 *);
	i32 (*get)(Me, u32, i32, const Address *, u32, const void *, u32, u32 *, void *);
	i32 (*set)(Me, u32, i32, const Address *, u32, const void *, u32, const void *);
	i32 (*start)(Me, u32, u32);
	i32 (*stop)(Me, u32, u32);
	i32 (*zero)(Me, u32, u32, f64 *, u64 *, u64 *);
	i32 (*will)(Me, u32, u32, u32, u8 *, u8 *);
	i32 (*begin)(Me, u32, u32, u32, u32, const void *);
	i32 (*work)(Me, u32, u32, u32, u32, u32, const void *, void *, void *);
	i32 (*end)(Me, u32, u32, u32, u32, const void *);
};

// ---- what it knows -------------------------------------------------------------------------------------------

static u32 refs;
// How many listen, and since when the clock runs.
static u32 running;
static u64 began;
static f64 ticks_a_sample;
static u32 active = 1;
static u32 noise = 0x1234567;

static f64 tick_rate(void) {
	u32 t[2] = {1, 1};
	mach_timebase_info(t);
	if (!t[0] || !t[1]) t[0] = t[1] = 1;
	// Ticks a second, over samples a second.
	return 1e9 * t[1] / t[0] / RATE;
}

// ---- properties ----------------------------------------------------------------------------------------------

static const Format form = {RATE, CODE('l', 'p', 'c', 'm'), 1 | 8, 4, 1, 4, 1, 32, 0};

static int out_scope(const Address *a) {
	return a->scope == OUTPUT;
}

// Writes one property of one object to `out`, which may be none, and says how long it is. -1: there is no such.
// Every answer comes from here, so what there is, how long it is and what it holds never disagree.
static int tell(u32 of, const Address *a, u32 qsize, const void *q, u32 room, void *out, i32 *err) {
	u32 *n = out;
	f64 *d = out;
	CF *s = out;
	u32 many;
#define FITS(size) do { if (out && room < (u32)(size)) { *err = BAD_SIZE; return 0; } } while (0)
#define NUMBER(v) do { FITS(4); if (out) *n = (v); return 4; } while (0)
#define TEXT(v) do { FITS(sizeof(CF)); if (out) *s = CFStringCreateWithCString(0, (v), 0x08000100); return sizeof(CF); } while (0)
// A list may be asked for in part.
#define LIST(k, v) do { if (!out) return (k) * 4; many = room / 4 < (u32)(k) ? room / 4 : (u32)(k); for (u32 i = 0; i < many; i++) n[i] = (v); return many * 4; } while (0)
	*err = OK;
	switch (of) {
	case PLUGIN:
		switch (a->what) {
		case CODE('b', 'c', 'l', 's'): NUMBER(CODE('a', 'o', 'b', 'j'));
		case CODE('c', 'l', 'a', 's'): NUMBER(CODE('a', 'p', 'l', 'g'));
		case CODE('s', 't', 'd', 'v'): NUMBER(0);
		case CODE('l', 'm', 'a', 'k'): TEXT(MAKER);
		case CODE('o', 'w', 'n', 'd'):
		case CODE('d', 'e', 'v', '#'): LIST(1, DEVICE);
		case CODE('b', 'o', 'x', '#'): LIST(0, 0);
		case CODE('u', 'i', 'd', 'b'): NUMBER(0);
		case CODE('u', 'i', 'd', 'd'): {
			u32 found = 0;
			FITS(4);
			if (out) {
				if (qsize != sizeof(CF) || !q || !*(CF *)q) { *err = BAD_SIZE; return 0; }
				CF own = CFStringCreateWithCString(0, UID, 0x08000100);
				if (own) {
					found = CFEqual(*(CF *)q, own) ? DEVICE : 0;
					CFRelease(own);
				}
				*n = found;
			}
			return 4;
		}
		case CODE('r', 's', 'r', 'c'): TEXT("");
		}
		return -1;
	case DEVICE:
		switch (a->what) {
		case CODE('b', 'c', 'l', 's'): NUMBER(CODE('a', 'o', 'b', 'j'));
		case CODE('c', 'l', 'a', 's'): NUMBER(CODE('a', 'd', 'e', 'v'));
		case CODE('s', 't', 'd', 'v'): NUMBER(PLUGIN);
		case CODE('l', 'n', 'a', 'm'): TEXT(NAME);
		case CODE('l', 'm', 'a', 'k'): TEXT(MAKER);
		case CODE('u', 'i', 'd', ' '): TEXT(UID);
		case CODE('m', 'u', 'i', 'd'): TEXT(UID ".1");
		case CODE('t', 'r', 'a', 'n'): NUMBER(CODE('v', 'i', 'r', 't'));
		case CODE('o', 'w', 'n', 'd'):
		case CODE('s', 't', 'm', '#'): LIST(out_scope(a) ? 0 : 1, STREAM);
		case CODE('a', 'k', 'i', 'n'): LIST(1, DEVICE);
		case CODE('c', 't', 'r', 'l'): LIST(0, 0);
		case CODE('c', 'l', 'k', 'd'): NUMBER(0);
		case CODE('l', 'i', 'v', 'n'): NUMBER(1);
		case CODE('g', 'o', 'i', 'n'): NUMBER(__atomic_load_n(&running, __ATOMIC_ACQUIRE) > 0);
		case CODE('d', 'f', 'l', 't'): NUMBER(!out_scope(a));
		case CODE('s', 'f', 'l', 't'): NUMBER(0);
		case CODE('l', 't', 'n', 'c'): NUMBER(0);
		case CODE('s', 'a', 'f', 't'): NUMBER(0);
		case CODE('h', 'i', 'd', 'n'): NUMBER(0);
		case CODE('r', 'i', 'n', 'g'): NUMBER(PERIOD);
		case CODE('n', 's', 'r', 't'):
			FITS(8);
			if (out) *d = RATE;
			return 8;
		case CODE('n', 's', 'r', '#'):
			FITS(sizeof(Range));
			if (out) *(Range *)out = (Range){RATE, RATE};
			return sizeof(Range);
		case CODE('d', 'c', 'h', '2'):
			FITS(8);
			if (out) n[0] = n[1] = 1;
			return 8;
		case CODE('s', 'r', 'n', 'd'):
			FITS(sizeof(Layout));
			// One channel, in the middle.
			if (out) *(Layout *)out = (Layout){0, 0, 1, {42, 0, {0, 0, 0}}};
			return sizeof(Layout);
		}
		return -1;
	case STREAM:
		switch (a->what) {
		case CODE('b', 'c', 'l', 's'): NUMBER(CODE('a', 'o', 'b', 'j'));
		case CODE('c', 'l', 'a', 's'): NUMBER(CODE('a', 's', 't', 'r'));
		case CODE('s', 't', 'd', 'v'): NUMBER(DEVICE);
		case CODE('o', 'w', 'n', 'd'): LIST(0, 0);
		case CODE('s', 'a', 'c', 't'): NUMBER(__atomic_load_n(&active, __ATOMIC_ACQUIRE));
		case CODE('s', 'd', 'i', 'r'): NUMBER(1);
		case CODE('t', 'e', 'r', 'm'): NUMBER(CODE('m', 'i', 'c', 'r'));
		case CODE('s', 'c', 'h', 'n'): NUMBER(1);
		case CODE('l', 't', 'n', 'c'): NUMBER(0);
		case CODE('s', 'f', 'm', 't'):
		case CODE('p', 'f', 't', ' '):
			FITS(sizeof(Format));
			if (out) *(Format *)out = form;
			return sizeof(Format);
		case CODE('s', 'f', 'm', 'a'):
		case CODE('p', 'f', 't', 'a'):
			FITS(sizeof(Ranged));
			if (out) *(Ranged *)out = (Ranged){form, {RATE, RATE}};
			return sizeof(Ranged);
		}
		return -1;
	}
	*err = NO_OBJECT;
	return -1;
}

static u8 has(Me me, u32 of, i32 pid, const Address *a) {
	i32 e;
	return a && tell(of, a, 0, 0, 0, 0, &e) >= 0;
}
static int may_set(u32 of, const Address *a) {
	return of == DEVICE && a->what == CODE('n', 's', 'r', 't') || of == STREAM && (a->what == CODE('s', 'f', 'm', 't') || a->what == CODE('p', 'f', 't', ' ') || a->what == CODE('s', 'a', 'c', 't'));
}
static i32 settable(Me me, u32 of, i32 pid, const Address *a, u8 *yes) {
	i32 e;
	if (!a || !yes) return BAD_CALL;
	if (tell(of, a, 0, 0, 0, 0, &e) < 0) return e ? e : NO_PROPERTY;
	*yes = may_set(of, a);
	return OK;
}
static i32 size(Me me, u32 of, i32 pid, const Address *a, u32 qsize, const void *q, u32 *n) {
	i32 e;
	if (!a || !n) return BAD_CALL;
	int k = tell(of, a, qsize, q, 0, 0, &e);
	if (k < 0) return e ? e : NO_PROPERTY;
	*n = (u32)k;
	return OK;
}
static i32 get(Me me, u32 of, i32 pid, const Address *a, u32 qsize, const void *q, u32 room, u32 *n, void *out) {
	i32 e;
	if (!a || !n || !out) return BAD_CALL;
	int k = tell(of, a, qsize, q, room, out, &e);
	if (k < 0) return e ? e : NO_PROPERTY;
	*n = (u32)k;
	return e;
}
static i32 set(Me me, u32 of, i32 pid, const Address *a, u32 qsize, const void *q, u32 n, const void *in) {
	i32 e;
	if (!a || !in) return BAD_CALL;
	if (tell(of, a, 0, 0, 0, 0, &e) < 0) return e ? e : NO_PROPERTY;
	if (!may_set(of, a)) return UNSUPPORTED;
	// It has one rate and one form. Asked for those, all is well.
	switch (a->what) {
	case CODE('n', 's', 'r', 't'):
		if (n != 8) return BAD_SIZE;
		return *(const f64 *)in == RATE ? OK : BAD_FORM;
	case CODE('s', 'a', 'c', 't'):
		if (n != 4) return BAD_SIZE;
		__atomic_store_n(&active, *(const u32 *)in != 0, __ATOMIC_RELEASE);
		return OK;
	default: {
		const Format *f = in;
		if (n != sizeof(Format)) return BAD_SIZE;
		return f->rate == RATE && f->kind == form.kind && f->channels == 1 && f->bits == 32 && (f->flags & 1) ? OK : BAD_FORM;
	}
	}
}

// ---- the sound -----------------------------------------------------------------------------------------------

static i32 start(Me me, u32 dev, u32 client) {
	if (dev != DEVICE) return NO_OBJECT;
	// macOS never calls these two at once.
	if (__atomic_load_n(&running, __ATOMIC_ACQUIRE) == 0) {
		__atomic_store_n(&began, mach_absolute_time(), __ATOMIC_RELEASE);
	}
	__atomic_add_fetch(&running, 1, __ATOMIC_ACQ_REL);
	return OK;
}
static i32 stop(Me me, u32 dev, u32 client) {
	if (dev != DEVICE) return NO_OBJECT;
	if (__atomic_load_n(&running, __ATOMIC_ACQUIRE) == 0) return BAD_CALL;
	__atomic_sub_fetch(&running, 1, __ATOMIC_ACQ_REL);
	return OK;
}

// The last mark on the clock that has passed: which sample it was, and when.
static i32 zero(Me me, u32 dev, u32 client, f64 *sample, u64 *at, u64 *seed) {
	if (dev != DEVICE) return NO_OBJECT;
	u64 t0 = __atomic_load_n(&began, __ATOMIC_ACQUIRE), now = mach_absolute_time();
	f64 each = ticks_a_sample * PERIOD;
	u64 k = now > t0 ? (u64)((f64)(now - t0) / each) : 0;
	*sample = (f64)k * PERIOD;
	*at = t0 + (u64)((f64)k * each);
	*seed = 1;
	return OK;
}

static i32 will(Me me, u32 dev, u32 client, u32 what, u8 *yes, u8 *in_place) {
	if (dev != DEVICE) return NO_OBJECT;
	if (yes) *yes = what == READ;
	if (in_place) *in_place = 1;
	return OK;
}
static i32 begin(Me me, u32 dev, u32 client, u32 what, u32 frames, const void *cycle) {
	return dev == DEVICE ? OK : NO_OBJECT;
}
static i32 work(Me me, u32 dev, u32 stream, u32 client, u32 what, u32 frames, const void *cycle, void *main, void *second) {
	if (dev != DEVICE || stream != STREAM) return NO_OBJECT;
	if (what == READ && main) {
		// Not nothing at all, which some apps take for a broken microphone, but far below what anybody hears:
		// two steps out of 32,768.
		f32 *s = main;
		u32 x = noise;
		for (u32 i = 0; i < frames; i++) {
			x ^= x << 13;
			x ^= x >> 17;
			x ^= x << 5;
			s[i] = (f32)(i32)x * (2.0f / 32768.0f / 2147483648.0f);
		}
		noise = x;
	}
	return OK;
}

// ---- the rest ------------------------------------------------------------------------------------------------

static i32 initialize(Me me, void *host) {
	ticks_a_sample = tick_rate();
	return OK;
}
static i32 create_device(Me me, CF about, const void *client, u32 *id) {
	return UNSUPPORTED;
}
static i32 destroy_device(Me me, u32 id) {
	return UNSUPPORTED;
}
static i32 client(Me me, u32 dev, const void *who) {
	return dev == DEVICE ? OK : NO_OBJECT;
}
static i32 change(Me me, u32 dev, u64 what, void *about) {
	return dev == DEVICE ? OK : NO_OBJECT;
}
static u32 add(void *me) {
	return __atomic_add_fetch(&refs, 1, __ATOMIC_RELAXED);
}
static u32 release(void *me) {
	u32 n = __atomic_load_n(&refs, __ATOMIC_RELAXED);
	return n ? __atomic_sub_fetch(&refs, 1, __ATOMIC_RELAXED) : 0;
}

static int same(Uuid a, const u8 *b) {
	for (int i = 0; i < 16; i++) if (a.b[i] != b[i]) return 0;
	return 1;
}
// Kinds of thing, as Apple numbers them: any object, and a sound driver's face.
static const u8 IS_ANY[16] = {0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46};
static const u8 IS_FACE[16] = {0xEE, 0xA5, 0x77, 0x3D, 0xCC, 0x43, 0x49, 0xF1, 0x8E, 0x00, 0x8F, 0x96, 0xE7, 0xD2, 0x3B, 0x17};

static Face face;
static Face *mine = &face;

static i32 query(void *me, Uuid what, void **out) {
	if (!out) return BAD_CALL;
	if (!same(what, IS_ANY) && !same(what, IS_FACE)) {
		*out = 0;
		return (i32)0x80000004;
	}
	add(me);
	*out = &mine;
	return OK;
}

static Face face = {
	0, query, add, release, initialize, create_device, destroy_device, client, client, change, change,
	has, settable, size, get, set, start, stop, zero, will, begin, work, begin,
};

__attribute__((visibility("default"))) void *MynaMicCreate(CF allocator, CF kind) {
	// macOS asks for nothing but the kind that Info.plist names: a sound driver.
	if (!kind) return 0;
	add(0);
	return &mine;
}
