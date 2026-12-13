// x86Sim: what a command buffer's shaders can reach without a command naming it, for mtlvk's mirrors.
//
// On a device that cannot import guest memory (Dozen, ...), mtlvk keeps its own copy of each buffer (a mirror) and
// copies only the mirrors a command buffer reaches to the GPU before it and back after it. The buffers and textures
// its commands name it sees itself; these it cannot: the resources whose addresses / resource IDs an argument
// encoder wrote into an argument buffer that is bound (transitively: an argument buffer in an argument buffer), and
// the resources of a heap the command buffer used (useHeap:). metalhostd records both here and sends the closure
// at commit as one VKMTL_C_TOUCH (vkmtl.m, -[VKMTLCommandBuffer vkSend]).
//
// Plain C (ids only, no objects) so that it builds and is tested on Linux: vkmtl_reach_test.c
// (cc -O1 -Wall -o vkmtl_reach_test vkmtl_reach_test.c -lpthread && ./vkmtl_reach_test).
#ifndef VKMTL_REACH_H
#define VKMTL_REACH_H
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// u64 -> u64, open addressing. Key 0 is an empty slot and ~0 a deleted one (neither is ever a key).
typedef struct {
	uint64_t *k, *v;
	size_t cap, live, used;  // used: live + deleted slots
} vkr_map;

#define VKR_DELETED (~(uint64_t)0)

static size_t vkr_slot(uint64_t key, size_t cap) {
	key ^= key >> 33; key *= 0xff51afd7ed558ccdULL; key ^= key >> 33;
	return (size_t)key & (cap - 1);
}
static uint64_t* vkr_find(const vkr_map* m, uint64_t key) {
	if (!m->cap) return NULL;
	for (size_t i = vkr_slot(key, m->cap);; i = (i + 1) & (m->cap - 1)) {
		if (m->k[i] == key) return &m->v[i];
		if (m->k[i] == 0) return NULL;
	}
}
static void vkr_insert_new(vkr_map* m, uint64_t key, uint64_t v) {
	size_t i = vkr_slot(key, m->cap);
	while (m->k[i] != 0 && m->k[i] != VKR_DELETED) i = (i + 1) & (m->cap - 1);
	if (m->k[i] == 0) m->used++;
	m->k[i] = key; m->v[i] = v; m->live++;
}
static void vkr_rehash(vkr_map* m) {
	size_t cap = 8;
	while (cap < (m->live + 1) * 2) cap *= 2;
	vkr_map n = { calloc(cap, 8), calloc(cap, 8), cap, 0, 0 };
	for (size_t i = 0; i < m->cap; i++)
		if (m->k[i] != 0 && m->k[i] != VKR_DELETED) vkr_insert_new(&n, m->k[i], m->v[i]);
	free(m->k); free(m->v);
	*m = n;
}
static void vkr_put(vkr_map* m, uint64_t key, uint64_t v) {
	uint64_t* p = vkr_find(m, key);
	if (p) { *p = v; return; }
	if ((m->used + 1) * 4 > m->cap * 3) vkr_rehash(m);
	vkr_insert_new(m, key, v);
}
static int vkr_del(vkr_map* m, uint64_t key) {
	uint64_t* p = vkr_find(m, key);
	if (!p) return 0;
	m->k[p - m->v] = VKR_DELETED;
	m->live--;
	return 1;
}
static void vkr_free(vkr_map* m) { free(m->k); free(m->v); memset(m, 0, sizeof(*m)); }

static pthread_mutex_t g_reach_lock = PTHREAD_MUTEX_INITIALIZER;
static vkr_map g_reach_args;   // argument buffer id -> vkr_map* (slot's byte offset + 1 -> resource id)
static vkr_map g_reach_heaps;  // heap key -> vkr_map* (resource id -> 1)

static vkr_map* vkr_sub(vkr_map* top, uint64_t key, int make) {
	uint64_t* p = vkr_find(top, key);
	if (p) return (vkr_map*)(uintptr_t)*p;
	if (!make) return NULL;
	vkr_map* s = calloc(1, sizeof(vkr_map));
	vkr_put(top, key, (uint64_t)(uintptr_t)s);
	return s;
}
static void vkr_forget(vkr_map* top, uint64_t key) {
	pthread_mutex_lock(&g_reach_lock);
	vkr_map* s = vkr_sub(top, key, 0);
	if (s) { vkr_free(s); free(s); vkr_del(top, key); }
	pthread_mutex_unlock(&g_reach_lock);
}

// An argument encoder wrote resource `res` (0: something that reaches no buffer, a sampler or nil) into argument
// buffer `buf` at byte offset `off`.
static void vkr_arg_set(uint64_t buf, uint64_t off, uint64_t res) {
	if (!buf) return;
	pthread_mutex_lock(&g_reach_lock);
	vkr_map* s = vkr_sub(&g_reach_args, buf, res != 0);
	if (s) {
		if (res) vkr_put(s, off + 1, res);
		else vkr_del(s, off + 1);
	}
	pthread_mutex_unlock(&g_reach_lock);
}
// Argument buffer `buf` is gone.
static void vkr_arg_forget(uint64_t buf) { vkr_forget(&g_reach_args, buf); }
// Resource `res` was made from heap `heap` / is gone / the heap is gone.
static void vkr_heap_add(uint64_t heap, uint64_t res) {
	if (!heap || !res) return;
	pthread_mutex_lock(&g_reach_lock);
	vkr_put(vkr_sub(&g_reach_heaps, heap, 1), res, 1);
	pthread_mutex_unlock(&g_reach_lock);
}
static void vkr_heap_remove(uint64_t heap, uint64_t res) {
	pthread_mutex_lock(&g_reach_lock);
	vkr_map* s = vkr_sub(&g_reach_heaps, heap, 0);
	if (s) vkr_del(s, res);
	pthread_mutex_unlock(&g_reach_lock);
}
static void vkr_heap_forget(uint64_t heap) { vkr_forget(&g_reach_heaps, heap); }

typedef struct { uint64_t* p; size_t n, cap; } vkr_list;
static void vkr_push(vkr_list* l, uint64_t v) {
	if (l->n == l->cap) { l->cap = l->cap ? l->cap * 2 : 16; l->p = realloc(l->p, l->cap * 8); }
	l->p[l->n++] = v;
}

// The resources reached from bound buffers `bufs` (their argument slots, and those of the argument buffers they
// hold, ...) and used heaps `heaps` (each resource of the heap, and its argument slots if it is an argument
// buffer), each once, the roots `bufs` left out (their commands name them). Returns the count; *out is malloc'd
// (NULL for none) and the caller frees it.
static size_t vkr_reach(const uint64_t* bufs, size_t nb, const uint64_t* heaps, size_t nh, uint64_t** out) {
	vkr_map seen = { 0 };
	vkr_list todo = { 0 }, res = { 0 };
	pthread_mutex_lock(&g_reach_lock);
	if (g_reach_args.live || (nh && g_reach_heaps.live)) {
		for (size_t i = 0; i < nb; i++)
			if (bufs[i] && !vkr_find(&seen, bufs[i])) { vkr_put(&seen, bufs[i], 1); vkr_push(&todo, bufs[i]); }
		for (size_t h = 0; h < nh; h++) {
			vkr_map* s = vkr_sub(&g_reach_heaps, heaps[h], 0);
			for (size_t i = 0; s && i < s->cap; i++) {
				uint64_t r = s->k[i];
				if (r == 0 || r == VKR_DELETED || vkr_find(&seen, r)) continue;
				vkr_put(&seen, r, 1); vkr_push(&todo, r); vkr_push(&res, r);
			}
		}
		while (todo.n) {
			vkr_map* s = vkr_sub(&g_reach_args, todo.p[--todo.n], 0);
			for (size_t i = 0; s && i < s->cap; i++) {
				if (s->k[i] == 0 || s->k[i] == VKR_DELETED) continue;
				uint64_t r = s->v[i];
				if (vkr_find(&seen, r)) continue;
				vkr_put(&seen, r, 1); vkr_push(&todo, r); vkr_push(&res, r);
			}
		}
	}
	pthread_mutex_unlock(&g_reach_lock);
	vkr_free(&seen); free(todo.p);
	*out = res.p;
	return res.n;
}
#endif
