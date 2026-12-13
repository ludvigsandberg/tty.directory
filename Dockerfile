# tty.directory: one binary, SQLite. See README.md "Deploy".
#
#   docker build -t ttyd .
#
# The app listens on 8080 (web), 2222 (ssh) and 2323 (telnet) inside the container and runs
# as an unprivileged user; publish host ports 22/23 onto 2222/2323 (deploy/compose.yml).

# ---- build -------------------------------------------------------------------------------
FROM rust:1.94-slim-bookworm AS build
WORKDIR /src

# Dependencies first, in their own layer: a stub crate with the real manifest.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src tests \
 && echo 'fn main() {}' > src/main.rs \
 && touch src/lib.rs tests/main.rs \
 && cargo build --release --locked \
 && rm -rf src tests

# `ttyd --version`: docker build --build-arg GIT_COMMIT=$(git rev-parse HEAD) …
ARG GIT_COMMIT=unknown
ENV TTYD_GIT_COMMIT=$GIT_COMMIT
COPY build.rs ./
COPY src src
COPY migrations migrations
COPY static static
COPY tests tests
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# ---- run ---------------------------------------------------------------------------------
# Debian slim (not distroless) so there's a shell for debugging. No CA bundle needed:
# the binary carries Mozilla's roots (webpki-roots).
FROM debian:bookworm-slim
RUN groupadd --system --gid 10001 ttyd \
 && useradd --system --uid 10001 --gid 10001 --home-dir /data --no-create-home \
        --shell /usr/sbin/nologin ttyd \
 && mkdir -p /data \
 && chown ttyd:ttyd /data
COPY --from=build /src/target/release/ttyd /usr/local/bin/ttyd
COPY seed /usr/share/ttyd/seed

USER ttyd
WORKDIR /data
ENV TTYD_ENV=prod \
    TTYD_DB_PATH=/data/ttyd.sqlite \
    TTYD_SSH_HOST_KEY=/data/ssh_host_ed25519 \
    TTYD_HTTP_ADDR=0.0.0.0:8080 \
    TTYD_SSH_ADDR=0.0.0.0:2222 \
    TTYD_TELNET_ADDR=0.0.0.0:2323
EXPOSE 8080 2222 2323
VOLUME /data
STOPSIGNAL SIGTERM
ENTRYPOINT ["ttyd"]
CMD ["serve"]
