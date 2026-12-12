# Rust 버전은 CI(.github/workflows/ci.yml)와 같이 올린다.
FROM rust:1.98-bookworm AS builder

WORKDIR /app

# 의존성만 먼저 빌드해 층으로 남긴다. Cargo.toml·Cargo.lock이 그대로면 소스만 바뀐 빌드는
# 이 층을 다시 써서 의존성을 컴파일하지 않는다. --locked: Cargo.lock과 다르면 실패.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
    && echo 'fn main() {}' > src/main.rs \
    && touch src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src

COPY src ./src
COPY migrations ./migrations

# 위 빈 소스보다 새 파일로 표시해 이 크레이트만 다시 빌드하게 한다.
RUN touch src/main.rs src/lib.rs \
    && cargo build --release --locked

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --create-home --shell /usr/sbin/nologin appuser

WORKDIR /app

COPY --from=builder --chown=appuser:appuser /app/target/release/device-lover-api ./device-lover-api
COPY --from=builder --chown=appuser:appuser /app/migrations ./migrations

ENV HOST=0.0.0.0
ENV PORT=4040

USER appuser

EXPOSE 4040

CMD ["./device-lover-api"]
