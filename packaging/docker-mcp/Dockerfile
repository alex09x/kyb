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
ARG MODEL_REPO=Xenova/multilingual-e5-small
RUN mkdir -p /model \
    && curl -fsSL -o /model/model.onnx \
       "https://huggingface.co/${MODEL_REPO}/resolve/main/onnx/model_quantized.onnx" \
    && curl -fsSL -o /model/tokenizer.json \
       "https://huggingface.co/${MODEL_REPO}/resolve/main/tokenizer.json"

# --- build, with Mitts (https://github.com/alex09x/mitts) at a pinned version ---
FROM rust:1-trixie AS builder
ARG MITTS_VERSION=0.5.12
RUN cargo install mitts --locked --version "${MITTS_VERSION}"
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
