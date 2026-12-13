// x86Sim: tests of vkmtl_reach.h (what metalhostd reports to mtlvk as reached without being named), on Linux:
//   cc -O1 -Wall -o vkmtl_reach_test vkmtl_reach_test.c -lpthread && ./vkmtl_reach_test
#include <stdio.h>
#include "vkmtl_reach.h"

static int failures;
#define CHECK(c) do { if (!(c)) { printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #c); failures++; } } while (0)

static int cmp(const void* a, const void* b) {
	uint64_t x = *(const uint64_t*)a, y = *(const uint64_t*)b;
	return x < y ? -1 : x > y;
}
// the reach as a sorted list, compared with `want` (sorted, n entries)
static int reach_is(const uint64_t* bufs, size_t nb, const uint64_t* heaps, size_t nh, const uint64_t* want, size_t n) {
	uint64_t* out;
	size_t got = vkr_reach(bufs, nb, heaps, nh, &out);
	if (got) qsort(out, got, 8, cmp);
	int ok = got == n && (n == 0 || memcmp(out, want, n * 8) == 0);
	if (!ok) {
		printf("  reach:");
		for (size_t i = 0; i < got; i++) printf(" %llu", (unsigned long long)out[i]);
		printf("\n");
	}
	free(out);
	return ok;
}

static void test_map(void) {
	// against a plain array: puts, overwrites, deletes and re-puts over many rehashes
	enum { N = 5000 };
	static uint64_t ref[N + 1];
	vkr_map m = { 0 };
	unsigned seed = 1;
	for (int round = 0; round < 200000; round++) {
		seed = seed * 1103515245 + 12345;
		uint64_t k = 1 + (seed >> 8) % N;
		if ((seed >> 4) % 3) { vkr_put(&m, k, round + 1); ref[k] = round + 1; }
		else { CHECK(vkr_del(&m, k) == (ref[k] != 0)); ref[k] = 0; }
	}
	size_t live = 0;
	for (uint64_t k = 1; k <= N; k++) {
		uint64_t* p = vkr_find(&m, k);
		CHECK(ref[k] ? p && *p == ref[k] : p == NULL);
		live += ref[k] != 0;
	}
	CHECK(m.live == live);
	CHECK(m.used * 4 <= m.cap * 3);
	vkr_free(&m);
}

static void test_args(void) {
	// argument buffer 10 holds buffer 11 at 0 and texture 12 at 8; 11 is itself an argument buffer holding 13,
	// which holds 10 (a cycle)
	vkr_arg_set(10, 0, 11);
	vkr_arg_set(10, 8, 12);
	vkr_arg_set(11, 16, 13);
	vkr_arg_set(13, 0, 10);
	uint64_t r10[] = { 10 };
	CHECK(reach_is(r10, 1, NULL, 0, (uint64_t[]){ 11, 12, 13 }, 3));
	// bound along with what it reaches: the bound ones are named already
	CHECK(reach_is((uint64_t[]){ 10, 11 }, 2, NULL, 0, (uint64_t[]){ 12, 13 }, 2));
	// a buffer that is no argument buffer reaches nothing
	CHECK(reach_is((uint64_t[]){ 99 }, 1, NULL, 0, NULL, 0));
	// slot 8 overwritten with another texture, then with a sampler (0: reaches nothing)
	vkr_arg_set(10, 8, 14);
	CHECK(reach_is(r10, 1, NULL, 0, (uint64_t[]){ 11, 13, 14 }, 3));
	vkr_arg_set(10, 8, 0);
	CHECK(reach_is(r10, 1, NULL, 0, (uint64_t[]){ 11, 13 }, 2));
	// the nested argument buffer released: its slots go with it (13 is no longer reached)
	vkr_arg_forget(11);
	CHECK(reach_is(r10, 1, NULL, 0, (uint64_t[]){ 11 }, 1));
	vkr_arg_forget(10);
	vkr_arg_forget(13);
	CHECK(g_reach_args.live == 0);
	CHECK(reach_is(r10, 1, NULL, 0, NULL, 0));
}

static void test_heaps(void) {
	// heap 100 made buffers 101, 102 and texture 103; 102 is an argument buffer holding 201 (not from the heap)
	vkr_heap_add(100, 101);
	vkr_heap_add(100, 102);
	vkr_heap_add(100, 103);
	vkr_heap_add(300, 301);
	vkr_arg_set(102, 0, 201);
	uint64_t h[] = { 100 };
	CHECK(reach_is(NULL, 0, h, 1, (uint64_t[]){ 101, 102, 103, 201 }, 4));
	// a heap used twice, or its resource also bound: each once, the bound one left out
	CHECK(reach_is((uint64_t[]){ 101 }, 1, (uint64_t[]){ 100, 100 }, 2, (uint64_t[]){ 102, 103, 201 }, 3));
	// a heap not used is not reached; two heaps used
	CHECK(reach_is(NULL, 0, (uint64_t[]){ 300 }, 1, (uint64_t[]){ 301 }, 1));
	CHECK(reach_is(NULL, 0, (uint64_t[]){ 100, 300 }, 2, (uint64_t[]){ 101, 102, 103, 201, 301 }, 5));
	// a resource released leaves its heap
	vkr_heap_remove(100, 101);
	CHECK(reach_is(NULL, 0, h, 1, (uint64_t[]){ 102, 103, 201 }, 3));
	// the heap released before its resources: their removal later is harmless
	vkr_heap_forget(100);
	vkr_heap_remove(100, 102);
	CHECK(reach_is(NULL, 0, h, 1, NULL, 0));
	vkr_heap_forget(300);
	vkr_arg_forget(102);
	CHECK(g_reach_heaps.live == 0 && g_reach_args.live == 0);
}

static void test_many(void) {
	// a bindless-style argument buffer of 20000 textures, and a heap of 20000 buffers
	for (uint64_t i = 0; i < 20000; i++) { vkr_arg_set(7, i * 8, 100000 + i); vkr_heap_add(8, 200000 + i); }
	uint64_t* out;
	size_t n = vkr_reach((uint64_t[]){ 7 }, 1, (uint64_t[]){ 8 }, 1, &out);
	CHECK(n == 40000);
	free(out);
	vkr_arg_forget(7);
	vkr_heap_forget(8);
}

int main(void) {
	test_map();
	test_args();
	test_heaps();
	test_many();
	printf("vkmtl_reach_test: %s\n", failures ? "FAIL" : "PASS");
	return failures != 0;
}
