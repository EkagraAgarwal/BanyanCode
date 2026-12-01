#include <stddef.h>

unsigned long inferframe_test_allocations = 0;

void *__real_malloc(size_t size);
void *__real_calloc(size_t count, size_t size);
void *__real_realloc(void *pointer, size_t size);

void *__wrap_malloc(size_t size)
{
    inferframe_test_allocations++;
    return __real_malloc(size);
}

void *__wrap_calloc(size_t count, size_t size)
{
    inferframe_test_allocations++;
    return __real_calloc(count, size);
}

void *__wrap_realloc(void *pointer, size_t size)
{
    inferframe_test_allocations++;
    return __real_realloc(pointer, size);
}

void inferframe_test_reset_allocations(void)
{
    inferframe_test_allocations = 0;
}
