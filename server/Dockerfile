# syntax=docker/dockerfile:1

# 1. Proton Mail Bridge, unchanged, from Proton's own repository. The commit pins what the tag must point to.
FROM golang:1.26-trixie AS bridge
ARG JOBS=2
ARG BRIDGE_VERSION=3.27.3
ARG BRIDGE_COMMIT=4bc8b5de314532a03d5a02fedbed919adb8740eb
RUN apt-get update && apt-get install -y --no-install-recommends libsecret-1-dev libfido2-dev libcbor-dev libssl-dev pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git init -q && git fetch -q --depth 1 https://github.com/ProtonMail/proton-bridge "refs/tags/v${BRIDGE_VERSION}:refs/tags/v${BRIDGE_VERSION}" \
 && git checkout -q "v${BRIDGE_VERSION}" && test "$(git rev-parse HEAD)" = "${BRIDGE_COMMIT}"
# What "make build-nogui" runs, without the launcher (it only installs updates). go.sum verifies every library.
RUN make gofiles && P=github.com/ProtonMail/proton-bridge/v3/internal/constants \
 && CGO_ENABLED=1 CGO_LDFLAGS="-lfido2 -lcbor -lssl -lcrypto" go build -p "$JOBS" -trimpath -o /out/bridge \
    -ldflags "-s -w -X $P.Version=${BRIDGE_VERSION}+git -X $P.Revision=${BRIDGE_COMMIT} -X $P.Tag=v${BRIDGE_VERSION} -X $P.BuildEnv=dev -X '$P.FullAppName=Proton Mail Bridge'" \
    ./cmd/Desktop-Bridge/ \
 && cp LICENSE /out/LICENSE

# 2. The gateway.
FROM rust:1.100.1-trixie AS gateway
ARG JOBS=2
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked --bin ugot-server -j "$JOBS"

# 3. What runs.
FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates gnupg pass tini libfido2-1 libsecret-1-0 \
 && rm -rf /var/lib/apt/lists/* /var/log/* \
 && useradd --uid 10001 --no-create-home --home-dir /data/home --shell /usr/sbin/nologin ugot \
 && install -d -o ugot -g ugot -m 700 /data /keys
COPY --from=bridge /out/bridge /usr/local/bin/bridge
COPY --from=bridge /out/LICENSE /usr/share/doc/proton-bridge/LICENSE
COPY --from=gateway /src/target/release/ugot-server /usr/local/bin/ugot-server
# Bridge may keep up to 2 GB of mail in memory while it fetches a mailbox. This makes it tidy up before that.
ENV GOMEMLIMIT=1800MiB
USER ugot
VOLUME ["/data", "/keys"]
EXPOSE 1993 1465 8443
HEALTHCHECK --interval=30s --timeout=6s --start-period=60s CMD ["ugot-server", "health"]
ENTRYPOINT ["tini", "--", "ugot-server"]
