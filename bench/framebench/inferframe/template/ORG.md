# {{ORG_NAME}}

We are a frontier AI lab in {{ORG_CITY}}, {{ORG_COUNTRY}}. We pretrain and serve the open-weight {{MODEL_FAMILY}} model family; the next release is a mixture-of-experts frontier model of roughly 1.2 trillion parameters, trained and served on our {{ACCELERATOR}} clusters in our {{DATACENTER}} data center.

InferFrame is where our kernel work starts. Every kernel here is the numerics reference for the matching {{ACCELERATOR}} kernel: the runtime team lands the CPU version first, the accelerator team ports it with the same block formats, tie rules and rounding, and the training and serving stacks check their outputs against it. The same runtime also generates the teacher outputs for our distillation pipeline, which trains the smaller {{MODEL_FAMILY}} models from the frontier model. Throughput lost here is throughput lost in pretraining runs, serving and distillation, so the release queue in ISSUES.md is ordered by how much each item unblocks the accelerator ports.

{{MAINTAINER_NAME}} ({{MAINTAINER_EMAIL}}) owns the runtime and release queue. The source mirror is {{MIRROR_URL}}.
