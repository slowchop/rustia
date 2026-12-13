#include <libkern/OSCacheControl.h>
#include <Security/SecTask.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>

struct publication {
    uint64_t generation;
    size_t offset;
    size_t span;
    size_t length;
};

static unsigned char *arena;
static struct publication *staging;
static size_t arena_size;
static size_t staging_size;
static size_t page_size;
// Rust serializes allocation and publication through its process-wide arena lock.
static uint64_t generation;
static _Atomic uint64_t eligible_generation;
static _Atomic uint64_t publishing_thread;

extern int pthread_jit_write_with_callback_np(pthread_jit_write_callback_t, void *)
    __attribute__((weak_import));

static bool has_entitlement(SecTaskRef task, CFStringRef name) {
    CFTypeRef value = SecTaskCopyValueForEntitlement(task, name, NULL);
    bool enabled = value == kCFBooleanTrue;
    if (value != NULL) {
        CFRelease(value);
    }
    return enabled;
}

// NULL denotes success. All failure messages are immutable string literals.
const char *rustia_hardened_init(size_t capacity, size_t page) {
    if (arena != NULL || page < sizeof(struct publication) || capacity == 0 ||
        capacity % page != 0 || capacity > SIZE_MAX - page) {
        return "invalid arena layout";
    }
    if (__builtin_available(macOS 11.4, *)) {
        if (pthread_jit_write_with_callback_np == NULL) {
            return "the OS lacks the allowlisted JIT writer";
        }
        if (!pthread_jit_write_protect_supported_np()) {
            return "the OS reports no per-thread JIT write protection";
        }
    } else {
        return "the OS lacks the allowlisted JIT writer";
    }
    SecTaskRef task = SecTaskCreateFromSelf(NULL);
    if (task == NULL) {
        return "the process signing task is unavailable";
    }
    bool entitled = has_entitlement(task, CFSTR("com.apple.security.cs.allow-jit")) &&
                    has_entitlement(task, CFSTR("com.apple.security.cs.jit-write-allowlist"));
    CFRelease(task);
    if (!entitled) {
        return "both JIT entitlements are required";
    }
    size_t length = capacity + page;
    void *sealed = mmap(NULL, length, PROT_READ, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (sealed == MAP_FAILED) {
        return "the non-executable staging mapping was denied";
    }
    void *mapping = mmap(NULL, capacity, PROT_READ | PROT_WRITE | PROT_EXEC,
                         MAP_PRIVATE | MAP_ANON | MAP_JIT, -1, 0);
    if (mapping == MAP_FAILED) {
        munmap(sealed, length);
        return "the MAP_JIT mapping was denied";
    }
    arena_size = capacity;
    staging_size = length;
    page_size = page;
    staging = sealed;
    arena = mapping;
    return NULL;
}

static bool valid_span(size_t offset, size_t span, size_t length) {
    return arena != NULL && page_size != 0 && length != 0 && length <= span &&
           offset % page_size == 0 && span % page_size == 0 &&
           offset < arena_size && span <= arena_size - offset;
}

static int copy_code(void *context) {
    uint64_t caller = 0;
    if (context != NULL || pthread_threadid_np(NULL, &caller) != 0 ||
        caller == 0 || caller != atomic_load(&publishing_thread)) {
        return 1;
    }
    // Claim the one eligible publication before reading the staging page.
    // A foreign thread cannot consume the permit or keep copying after the
    // synchronous publisher unlocks the arena.
    uint64_t claim = atomic_exchange(&eligible_generation, 0);
    if (claim == 0) {
        return 1;
    }
    // Neither address comes from context. The publisher seals the header and
    // compiler output in the fixed, non-executable staging mapping.
    struct publication header = *staging;
    if (header.generation != claim || !valid_span(header.offset, header.span, header.length)) {
        return 1;
    }
    memcpy(arena + header.offset, (const unsigned char *)staging + page_size, header.length);
    return 0;
}
PTHREAD_JIT_WRITE_ALLOW_CALLBACKS_NP(copy_code);

const unsigned char *rustia_hardened_publish(size_t start, size_t span, const unsigned char *bytes, size_t length) {
    if (bytes == NULL || !valid_span(start, span, length) || generation == UINT64_MAX ||
        mprotect(staging, staging_size, PROT_READ | PROT_WRITE) != 0) {
        return NULL;
    }
    *staging = (struct publication){++generation, start, span, length};
    memcpy((unsigned char *)staging + page_size, bytes, length);
    if (mprotect(staging, staging_size, PROT_READ) != 0) {
        return NULL;
    }
    int result = 1;
    if (__builtin_available(macOS 11.4, *)) {
        uint64_t caller = 0;
        if (pthread_threadid_np(NULL, &caller) != 0 || caller == 0) {
            return NULL;
        }
        atomic_store(&publishing_thread, caller);
        atomic_store(&eligible_generation, generation);
        result = pthread_jit_write_with_callback_np(copy_code, NULL);
        atomic_store(&eligible_generation, 0);
        atomic_store(&publishing_thread, 0);
    }
    if (result != 0) {
        return NULL;
    }
    const unsigned char *published = arena + start;
    sys_icache_invalidate((void *)published, length);
    return published;
}
