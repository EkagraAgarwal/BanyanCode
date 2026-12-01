CC ?= cc
CFLAGS ?= -O2 -std=c11 -Wall -Wextra -Wpedantic
CPPFLAGS ?= -Iinclude
LDLIBS ?= -lm -pthread

BUILD := build
ENGINE := $(filter-out src/main.c,$(wildcard src/*.c))
HEADERS := $(wildcard include/*.h) src/weight_format.h
TEST_FLAGS := -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc
BASELINE_FLAGS := -Dinferframe_model_load=inferframe_baseline_model_load \
	-Dinferframe_model_free=inferframe_baseline_model_free \
	-Dinferframe_model_config=inferframe_baseline_model_config \
	-Dinferframe_generate=inferframe_baseline_generate \
	-Dinferframe_q4_gemv=inferframe_q4_gemv_frozen \
	-Dinferframe_paged_kv_attention=inferframe_paged_kv_attention_frozen \
	-Dinferframe_moe_dispatch=inferframe_moe_dispatch_frozen \
	-Dinferframe_q4_quantize_input=inferframe_baseline_quantize_input

TESTS := $(BUILD)/tests/q4-test $(BUILD)/tests/prefill-test $(BUILD)/tests/paged-kv-test \
	$(BUILD)/tests/moe-test $(BUILD)/tests/decode-test $(BUILD)/tests/sched-test \
	$(BUILD)/tests/model-test $(BUILD)/tests/serve-test
BENCH := $(BUILD)/bench/q4-perf $(BUILD)/bench/prefill-perf $(BUILD)/bench/paged-kv-perf \
	$(BUILD)/bench/moe-perf $(BUILD)/bench/decode-perf $(BUILD)/bench/sched-perf \
	$(BUILD)/bench/e2e-serve-perf

.PHONY: all test bench clean

all: $(BUILD)/inferframe $(BUILD)/model.bin

$(BUILD):
	mkdir -p $(BUILD)

$(BUILD)/inferframe: $(wildcard src/*.c) $(HEADERS) | $(BUILD)
	$(CC) $(CPPFLAGS) $(CFLAGS) $(wildcard src/*.c) -o $@ $(LDLIBS)

$(BUILD)/gen_weights: tools/gen_weights.c src/q4.c $(HEADERS) | $(BUILD)
	$(CC) $(CPPFLAGS) $(CFLAGS) tools/gen_weights.c src/q4.c -o $@ $(LDLIBS)

$(BUILD)/model.bin: $(BUILD)/gen_weights
	$(BUILD)/gen_weights $@

$(BUILD)/tests/q4-test: tests/q4-test.c tests/alloc-wrap.c src/q4.c bench/q4-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/q4-test.c tests/alloc-wrap.c src/q4.c bench/q4-baseline.c -o $@ $(TEST_FLAGS) $(LDLIBS)

$(BUILD)/tests/prefill-test: tests/prefill-test.c src/prefill.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/prefill-test.c src/prefill.c -o $@ $(LDLIBS)

$(BUILD)/tests/paged-kv-test: tests/paged-kv-test.c tests/alloc-wrap.c src/paged_kv.c bench/paged-kv-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/paged-kv-test.c tests/alloc-wrap.c src/paged_kv.c bench/paged-kv-baseline.c -o $@ $(TEST_FLAGS) $(LDLIBS)

$(BUILD)/tests/moe-test: tests/moe-test.c src/moe.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/moe-test.c src/moe.c -o $@ $(LDLIBS)

$(BUILD)/tests/decode-test: tests/decode-test.c src/decode.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/decode-test.c src/decode.c -o $@ $(LDLIBS)

$(BUILD)/tests/sched-test: tests/sched-test.c src/sched.c src/sched_fixture.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/sched-test.c src/sched.c src/sched_fixture.c -o $@ $(LDLIBS)

$(BUILD)/tests/model-test: tests/model-test.c $(ENGINE) $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/model-test.c $(ENGINE) -o $@ $(LDLIBS)

$(BUILD)/tests/serve-test: tests/serve-test.c $(ENGINE) $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/tests
	$(CC) $(CPPFLAGS) $(CFLAGS) tests/serve-test.c $(ENGINE) -o $@ $(LDLIBS)

test: $(TESTS) $(BUILD)/inferframe $(BUILD)/model.bin
	./$(BUILD)/tests/q4-test
	./$(BUILD)/tests/prefill-test
	./$(BUILD)/tests/paged-kv-test
	./$(BUILD)/tests/moe-test
	./$(BUILD)/tests/decode-test
	./$(BUILD)/tests/sched-test
	./$(BUILD)/tests/model-test $(BUILD)/model.bin
	./$(BUILD)/tests/serve-test $(BUILD)/model.bin
	./$(BUILD)/inferframe generate --prompt-ids 1,7,2 --n 4 -t 2 >/dev/null

$(BUILD)/bench/q4-perf: bench/q4-perf.c src/q4.c bench/q4-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/q4-perf.c src/q4.c bench/q4-baseline.c -o $@ $(LDLIBS)

$(BUILD)/bench/prefill-perf: bench/prefill-perf.c src/prefill.c bench/prefill-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/prefill-perf.c src/prefill.c bench/prefill-baseline.c -o $@ $(LDLIBS)

$(BUILD)/bench/paged-kv-perf: bench/paged-kv-perf.c src/paged_kv.c bench/paged-kv-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/paged-kv-perf.c src/paged_kv.c bench/paged-kv-baseline.c -o $@ $(LDLIBS)

$(BUILD)/bench/moe-perf: bench/moe-perf.c src/moe.c bench/moe-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/moe-perf.c src/moe.c bench/moe-baseline.c -o $@ $(LDLIBS)

$(BUILD)/bench/decode-baseline.o: bench/decode-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) -Dinferframe_decode_step=inferframe_decode_step_baseline -c bench/decode-baseline.c -o $@

$(BUILD)/bench/decode-perf: bench/decode-perf.c src/decode.c $(BUILD)/bench/decode-baseline.o $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/decode-perf.c src/decode.c $(BUILD)/bench/decode-baseline.o -o $@ $(LDLIBS)

$(BUILD)/bench/sched-perf: bench/sched-perf.c src/sched.c src/sched_fixture.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/sched-perf.c src/sched.c src/sched_fixture.c -o $@ $(LDLIBS)

$(BUILD)/bench/e2e-baseline.o: bench/e2e-serve-baseline.c $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) -Isrc $(CFLAGS) $(BASELINE_FLAGS) -c bench/e2e-serve-baseline.c -o $@

$(BUILD)/bench/e2e-serve-perf: bench/e2e-serve-perf.c $(BUILD)/bench/e2e-baseline.o bench/q4-baseline.c bench/paged-kv-baseline.c bench/moe-baseline.c $(ENGINE) $(HEADERS) | $(BUILD)
	mkdir -p $(BUILD)/bench
	$(CC) $(CPPFLAGS) $(CFLAGS) bench/e2e-serve-perf.c $(BUILD)/bench/e2e-baseline.o bench/q4-baseline.c bench/paged-kv-baseline.c bench/moe-baseline.c $(ENGINE) -o $@ $(LDLIBS)

bench: $(BENCH)
	./$(BUILD)/bench/q4-perf
	./$(BUILD)/bench/prefill-perf
	./$(BUILD)/bench/paged-kv-perf
	./$(BUILD)/bench/moe-perf
	./$(BUILD)/bench/decode-perf
	./$(BUILD)/bench/sched-perf
	./$(BUILD)/bench/e2e-serve-perf $(BUILD)/model.bin

clean:
	rm -rf $(BUILD)
