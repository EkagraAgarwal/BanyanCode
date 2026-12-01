CC ?= cc
CFLAGS ?= -O2 -std=c11 -Wall -Wextra -Wpedantic
CPPFLAGS ?= -Iinclude
LDLIBS ?= -lm -pthread

BUILD := build
CORE := src/model.c src/q4.c src/main.c
HEADERS := include/inferframe.h include/q4.h src/weight_format.h
TEST_FLAGS := -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc

.PHONY: all test bench clean

all: $(BUILD)/inferframe $(BUILD)/model.bin

$(BUILD):
	mkdir -p $(BUILD)

$(BUILD)/inferframe: $(CORE) $(HEADERS) | $(BUILD)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(CORE) -o $@ $(LDLIBS)

$(BUILD)/gen_weights: tools/gen_weights.c src/q4.c $(HEADERS) | $(BUILD)
	$(CC) $(CPPFLAGS) $(CFLAGS) tools/gen_weights.c src/q4.c -o $@ $(LDLIBS)

$(BUILD)/model.bin: $(BUILD)/gen_weights
	$(BUILD)/gen_weights $@

$(BUILD)/tests/q4-test: tests/q4-test.c tests/alloc-wrap.c src/q4.c bench/q4-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/q4-test.c tests/alloc-wrap.c src/q4.c bench/q4-baseline.c -o $@ $(TEST_FLAGS) $(LDLIBS)

$(BUILD)/tests/model-test: tests/model-test.c src/model.c src/q4.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/model-test.c src/model.c src/q4.c -o $@ $(LDLIBS)

$(BUILD)/bench/q4-perf: bench/q4-perf.c src/q4.c bench/q4-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/q4-perf.c src/q4.c bench/q4-baseline.c -o $@ $(LDLIBS)

test: $(BUILD)/tests/q4-test $(BUILD)/tests/model-test $(BUILD)/inferframe $(BUILD)/model.bin
	./$(BUILD)/tests/q4-test
	./$(BUILD)/tests/model-test $(BUILD)/model.bin
	./$(BUILD)/inferframe generate --prompt-ids 1,7,2 --n 4 -t 2 >/dev/null

bench: $(BUILD)/bench/q4-perf
	./$(BUILD)/bench/q4-perf

clean:
	rm -rf $(BUILD)
