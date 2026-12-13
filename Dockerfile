# --- embedding model (baked in, so the container has no network dependency) ---
FROM debian:trixie-slim AS model
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
# Pinned to one commit of the model repository and checked by SHA-256, so a
# change upstream cannot change what the image embeds with. A new pin changes
# all three values together (packaging/docker-mcp/Dockerfile and ci.yml too).
ARG MODEL_REPO=Xenova/multilingual-e5-small
ARG MODEL_REVISION=761b726dd34fb83930e26aab4e9ac3899aa1fa78
ARG MODEL_SHA256=f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193
ARG TOKENIZER_SHA256=0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39
RUN mkdir -p /model \
    && curl -fsSL -o /model/model.onnx \
       "https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}/onnx/model_quantized.onnx" \
    && curl -fsSL -o /model/tokenizer.json \
       "https://huggingface.co/${MODEL_REPO}/resolve/${MODEL_REVISION}/tokenizer.json" \
    && printf '%s  %s\n' "${MODEL_SHA256}" /model/model.onnx "${TOKENIZER_SHA256}" /model/tokenizer.json \
       | sha256sum -c -

# --- build ---
# Built with Mitts (https://github.com/alex09x/mitts), installed at a pinned
# version from its verified release binary.
FROM rust:1-trixie AS builder
ARG MITTS_VERSION=0.5.12
RUN curl -fsSL https://mittsbuild.com/install.sh | MITTS_VERSION="v${MITTS_VERSION}" sh
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
# build.rs assembles the web UI from src/web at compile time; without it there is no OUT_DIR
COPY src ./src
RUN mitts build --release --locked --bin kyb-server

# --- runtime ---
# trixie, not bookworm: the prebuilt ONNX Runtime that `ort` downloads needs
# glibc >= 2.38 (__isoc23_* symbols), which bookworm's 2.36 does not have.
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends zlib1g libgomp1 tzdata \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/target/release/kyb-server /usr/local/bin/kyb-server
COPY --from=model /model /model

# /data — external directory: the git canon, index and audit log live on the host
ENV KYB_DATA=/data/kyb-data \
    KYB_AUTH_FILE=/data/auth.json \
    KYB_INDEX=/data/index \
    KYB_AUDIT=/data/audit.jsonl \
    KYB_MODEL=/model \
    KYB_ADDR=0.0.0.0:9310
# Inside a container the server always binds 0.0.0.0, and the published port
# decides who reaches it (compose: loopback). Set here so the server's refusal
# of an unset KYB_AUTH on a reachable address leaves container access as it was.
ENV KYB_AUTH=off
VOLUME /data
EXPOSE 9310
CMD ["kyb-server"]
