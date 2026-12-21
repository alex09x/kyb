# KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
#
# The image for the Docker MCP Toolkit (docker/mcp-registry, `source.dockerfile`).
# The same kyb-server as the main image, built the same way, but spoken to over
# stdio: kyb-mcp-stdio runs the server on the container's loopback and relays
# MCP between it and stdin/stdout. The main Dockerfile stays the HTTP server.
#
# Build from the repository root:
#   docker build -f packaging/docker-mcp/Dockerfile -t kyb-mcp .
# Run as the Toolkit does, with the knowledge base in a named volume:
#   docker run -i --rm -v kyb-data:/data kyb-mcp

# --- embedding model (baked in, so the container needs no network) ---
FROM debian:trixie-slim AS model
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
# Pinned to one commit of the model repository and checked by SHA-256, so a
# change upstream cannot change what the image embeds with. A new pin changes
# all three values together (the root Dockerfile and ci.yml too).
ARG MODEL_REPO=Xenova/bge-base-en-v1.5
ARG MODEL_REVISION=4d6cd88e18e51a5e020c2c305726d76ada9c03cf
ARG MODEL_SHA256=c9729cc84cbd0e9fecc759505d2be65916c9fe05222d7ea26c65fcb3382af38d
ARG TOKENIZER_SHA256=d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66
RUN mkdir -p /model \
    && curl -fsSL -o /model/model.onnx \
       "https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}/onnx/model_quantized.onnx" \
    && curl -fsSL -o /model/tokenizer.json \
       "https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}/tokenizer.json" \
    && printf '%s  %s\n' "${MODEL_SHA256}" /model/model.onnx "${TOKENIZER_SHA256}" /model/tokenizer.json \
       | sha256sum -c -

# Install the latest stable Mitts release from the official installer.
FROM rust:1-trixie AS builder
RUN curl -fsSL --retry 3 https://mittsbuild.com/install.sh -o /tmp/mitts-install.sh \
    && sh /tmp/mitts-install.sh && mitts --version
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
RUN mitts build --release --locked --bin kyb-server

# --- runtime ---
FROM debian:trixie-slim
# curl only talks to the server on the container's own loopback
RUN apt-get update \
    && apt-get install -y --no-install-recommends zlib1g libgomp1 tzdata curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --no-create-home kyb \
    && mkdir -p /data \
    && chown kyb /data
COPY --from=builder /src/target/release/kyb-server /usr/local/bin/kyb-server
COPY --from=model /model /model
COPY packaging/docker-mcp/kyb-mcp-stdio /usr/local/bin/kyb-mcp-stdio

# /data: the git canon, the index and the audit log; a named volume keeps them.
# The working directory puts the server's default ./auth.json there too.
WORKDIR /data
ENV KYB_DATA=/data/kyb-data \
    KYB_INDEX=/data/index \
    KYB_AUDIT=/data/audit.jsonl \
    KYB_MODEL=/model \
    KYB_ADDR=127.0.0.1:9310
VOLUME /data
USER kyb
ENTRYPOINT ["/usr/local/bin/kyb-mcp-stdio"]
