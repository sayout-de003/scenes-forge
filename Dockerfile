FROM node:22-slim AS frontend-builder
WORKDIR /app/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1.88-slim AS rust-builder
WORKDIR /app
RUN apt-get update && apt-get install -y pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
RUN cargo build --release -p sceneforge-server -p sceneforge-mcp

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y ffmpeg ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /app/target/release/sceneforge-server /usr/local/bin/sceneforge-server
COPY --from=rust-builder /app/target/release/sceneforge-mcp /usr/local/bin/sceneforge-mcp
COPY --from=frontend-builder /app/frontend/dist /app/frontend/dist
VOLUME ["/app/storage", "/app/data"]
EXPOSE 8080
ENV SCENEFORGE_BIND=0.0.0.0:8080
ENV SCENEFORGE_DATABASE_URL=sqlite:///app/data/sceneforge.db
ENV SCENEFORGE_STORAGE_ROOT=/app/storage
ENV SCENEFORGE_FRONTEND_DIST=/app/frontend/dist
# Optional local voice tools (mount or install into /opt): Piper TTS + Rhubarb Lip Sync
ENV SCENEFORGE_PIPER_BIN=/opt/piper/piper
ENV SCENEFORGE_PIPER_VOICES=/opt/piper/voices
ENV SCENEFORGE_RHUBARB_BIN=/opt/rhubarb/rhubarb
CMD ["sceneforge-server"]
