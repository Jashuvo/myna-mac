// Runs the microphone the way macOS's sound system does, anywhere: every property of every object, then the sound.
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <math.h>
static unsigned long long clock_now = 1000000;
#include "mic.c"
static const char *texts[64];
CF CFStringCreateWithCString(CF a, const char *t, u32 e) { return strdup(t); }
void CFRelease(CF s) { free((void *)s); }
u8 CFEqual(CF a, CF b) { return !strcmp(a, b); }
u64 mach_absolute_time(void) { return clock_now; }
i32 mach_timebase_info(u32 *t) { t[0] = 125; t[1] = 3; return 0; }
#define MUST(x) do { if (!(x)) { printf("line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
int main(void) {
	Uuid wrong = {{1}}, f, any;
	memcpy(&f, IS_FACE, 16); memcpy(&any, IS_ANY, 16);
	MUST(!MynaMicCreate(0, 0));
	Me me = MynaMicCreate(0, &wrong);
	MUST(me);
	void *out = 0;
	MUST((*me)->query(me, wrong, &out) == (i32)0x80000004 && !out);
	MUST((*me)->query(me, f, &out) == 0 && out == (void *)me);
	MUST((*me)->query(me, any, &out) == 0 && out == (void *)me);
	(*me)->release(me); (*me)->release(me);
	MUST((*me)->initialize(me, 0) == 0);
	MUST(sizeof(Format) == 40 && sizeof(Ranged) == 56 && sizeof(Layout) == 32 && sizeof(Face) == 23 * 8);
	const char *all = "bcls clas stdv lnam lmak ownd dev# box# uidb uidd rsrc uid  muid tran stm# akin ctrl clkd livn goin dflt sflt ltnc saft hidn ring nsrt nsr# dch2 srnd sact sdir term schn sfmt pft  sfma pfta zzzz";
	u32 scopes[3] = {GLOBAL, INPUT, OUTPUT};
	int there = 0;
	for (u32 of = 0; of <= 4; of++) for (const char *p = all; *p; p += p[4] ? 5 : 4) for (int s = 0; s < 3; s++) {
		Address a = {CODE(p[0], p[1], p[2], p[3]), scopes[s], 0};
		u32 n = 0, k = 0;
		u8 h = (*me)->has(me, of, 1, &a), w = 9;
		i32 r = (*me)->size(me, of, 1, &a, 0, 0, &n);
		MUST(h == (r == 0));
		CF q = CFStringCreateWithCString(0, UID, 0);
		int needs = a.what == CODE('u', 'i', 'd', 'd');
		if (!h) {
			char b[64];
			MUST(r == (of < 1 || of > 3 ? NO_OBJECT : NO_PROPERTY));
			MUST((*me)->get(me, of, 1, &a, 0, 0, 64, &k, b) == r && (*me)->settable(me, of, 1, &a, &w) == r && (*me)->set(me, of, 1, &a, 0, 0, 4, b) == r);
			continue;
		}
		there++;
		MUST(n <= 64);
		unsigned char b[80];
		memset(b, 0xAB, 80);
		MUST((*me)->get(me, of, 1, &a, needs ? sizeof q : 0, needs ? &q : 0, n, &k, b) == 0 && k == n);
		MUST(b[n] == 0xAB);
		// Never a byte more than there is room for.
		if (n) {
			memset(b, 0xAB, 80);
			r = (*me)->get(me, of, 1, &a, needs ? sizeof q : 0, needs ? &q : 0, n - 1, &k, b);
			int list = strchr("#", p[3]) && a.what != CODE('n', 's', 'r', '#') || !strncmp(p, "ownd", 4) || !strncmp(p, "akin", 4) || !strncmp(p, "ctrl", 4);
			MUST(list ? r == 0 && k == (n - 1) / 4 * 4 : r == BAD_SIZE);
			MUST(b[n - 1] == 0xAB);
		}
		MUST((*me)->settable(me, of, 1, &a, &w) == 0 && w == may_set(of, &a));
	}
	MUST(there > 100);
	Address a = {CODE('u', 'i', 'd', 'd'), GLOBAL, 0};
	CF q = "something else"; u32 id = 7, k;
	MUST((*me)->get(me, 1, 1, &a, sizeof q, &q, 4, &k, &id) == 0 && id == 0);
	q = UID;
	MUST((*me)->get(me, 1, 1, &a, sizeof q, &q, 4, &k, &id) == 0 && id == DEVICE);
	a.what = CODE('s', 't', 'm', '#'); a.scope = OUTPUT;
	MUST((*me)->size(me, 2, 1, &a, 0, 0, &k) == 0 && k == 0);
	a.scope = INPUT;
	MUST((*me)->size(me, 2, 1, &a, 0, 0, &k) == 0 && k == 4);
	a.what = CODE('n', 's', 'r', 't');
	f64 rate = 48000, other = 44100;
	MUST((*me)->set(me, 2, 1, &a, 0, 0, 8, &rate) == 0 && (*me)->set(me, 2, 1, &a, 0, 0, 8, &other) == BAD_FORM);
	// The sound: two listen, one goes.
	a.what = CODE('g', 'o', 'i', 'n');
	MUST((*me)->start(me, 9, 1) == NO_OBJECT && (*me)->stop(me, 2, 1) == BAD_CALL);
	MUST((*me)->start(me, 2, 1) == 0 && (*me)->start(me, 2, 2) == 0 && (*me)->stop(me, 2, 1) == 0);
	MUST((*me)->get(me, 2, 1, &a, 0, 0, 4, &k, &id) == 0 && id == 1);
	// An hour on a clock of 24 million ticks a second.
	f64 s0, last = -1; u64 at, seed; u64 t0 = clock_now;
	for (u64 i = 0; i < 360000; i++) {
		clock_now = t0 + i * 240000;
		MUST((*me)->zero(me, 2, 1, &s0, &at, &seed) == 0 && seed == 1);
		MUST(at <= clock_now && clock_now - at <= PERIOD * 500 + 2 && s0 >= last);
		MUST(fabs((f64)(at - t0) / 24e6 - s0 / 48000) < 1e-6);
		last = s0;
	}
	u8 yes = 9, in = 9;
	MUST((*me)->will(me, 2, 1, READ, &yes, &in) == 0 && yes == 1 && in == 1);
	MUST((*me)->will(me, 2, 1, CODE('r', 'i', 't', 'e'), &yes, &in) == 0 && yes == 0);
	static f32 b[4801];
	b[4800] = 5;
	f64 sum = 0, top = 0, square = 0; int n = 0;
	for (int r = 0; r < 100; r++) {
		MUST((*me)->begin(me, 2, 1, READ, 4800, 0) == 0 && (*me)->work(me, 2, 3, 1, READ, 4800, 0, b, 0) == 0 && (*me)->end(me, 2, 1, READ, 4800, 0) == 0);
		for (int i = 0; i < 4800; i++, n++) { sum += b[i]; square += b[i] * b[i]; if (fabs(b[i]) > top) top = fabs(b[i]); }
	}
	MUST(b[4800] == 5 && top > 5e-5 && top < 6.2e-5 && fabs(sum / n) < 1e-6);
	MUST((*me)->stop(me, 2, 2) == 0 && (*me)->get(me, 2, 1, &a, 0, 0, 4, &k, &id) == 0 && id == 0);
	printf("ok: %d answers, %.0f dB\n", there, 20 * log10(sqrt(square / n)));
	return 0;
}
