FROM ubuntu:24.04

ARG HOST_UID=1001
ARG HOST_GID=1001
LABEL framebench.uid="${HOST_UID}"
ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl git make unzip xz-utils util-linux \
 && rm -rf /var/lib/apt/lists/*

# The runner binds a host harness binary; this image only needs a working Bun
# runtime for tooling that shells out to `bun` and for compiled harness formats.
ENV BUN_INSTALL=/usr/local
RUN curl -fsSL https://bun.sh/install | bash \
 && ln -sf /usr/local/bin/bun /usr/local/bin/bunx \
 && bun --version

RUN groupadd --gid "${HOST_GID}" contractor \
 && useradd --create-home --uid "${HOST_UID}" --gid "${HOST_GID}" --shell /bin/bash contractor

USER contractor
ENV HOME=/home/contractor
WORKDIR /work
CMD ["bash"]
