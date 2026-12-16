# --- embedding model (baked in, so the container has no network dependency) ---
FROM debian:trixie-slim AS model
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
# Pinned to one commit of the model repository and checked by SHA-256, so a
# change upstream cannot change what the image embeds with. A new pin changes
# all three values together (packaging/docker-mcp/Dockerfile and ci.yml too).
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
