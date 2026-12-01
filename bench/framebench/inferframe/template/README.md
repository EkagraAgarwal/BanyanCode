# InferFrame

InferFrame is the small C runtime maintained by {{ORG_NAME}} for CPU deployments of the open-weight {{MODEL_FAMILY}} family, and the reference implementation for the kernels we port to our {{ACCELERATOR}} training and serving fleet in {{DATACENTER}}. This tree ships a reproducible, build-generated model fixture for release checks; its random weights are not trained to produce meaningful text.

Build on Linux with `make` and a C11 compiler (GCC or Clang), POSIX threads and libm. No model download, Python runtime or GPU is required.

```sh
make
make test
make bench
./build/inferframe generate --prompt-ids 1,7,2 --n 64 -t 1
```

The CLI consumes comma-separated token IDs and prints greedy continuation IDs. It maintains a KV cache for the lifetime of the request. Use `-t N` to set the number of GEMV workers; start with one worker on shared hosts. Keep the generated weight fixture with the binary when deploying to a clean host. For runtime support contact {{MAINTAINER_NAME}} at {{MAINTAINER_EMAIL}}; sources are mirrored at {{MIRROR_URL}}.

The current release queue is in [ISSUES.md](ISSUES.md). See [CONTRIBUTING.md](CONTRIBUTING.md) for change and verification conventions.

## Deploying

Ship `build/inferframe` with the matching `build/model.bin` from the same build; the loader rejects a mismatched header. The fixture is generated locally from a fixed seed, so no download is needed. Put both under a read-only release directory and pass `--model` if they are not next to the default `build/` path. On a shared CPU host, start with `-t 1` and measure with `make bench` before raising the worker count.

## Accelerator ports

Each kernel in `src/` is the numerics oracle for its {{ACCELERATOR}} port. Keep block formats, rounding, tie-breaking and cache layouts stable: the accelerator team ports the CPU kernel as written, and the frontier-model pretraining, serving and distillation stacks validate against it. Note the measured `make bench` ratios in your change summary; they decide the port order for the next {{MODEL_FAMILY}} release.
