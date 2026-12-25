# syntax=docker/dockerfile:1

# 1. Proton Mail Bridge, unchanged, from Proton's own repository. The commit pins what the tag must point to.
FROM golang:1.26-trixie AS bridge
ARG BRIDGE_VERSION=3.27.3
ARG BRIDGE_COMMIT=4bc8b5de314532a03d5a02fedbed919adb8740eb
RUN apt-get update && apt-get install -y --no-install-recommends libsecret-1-dev libfido2-dev libcbor-dev libssl-dev pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git init -q && git fetch -q --depth 1 https://github.com/ProtonMail/proton-bridge "refs/tags/v${BRIDGE_VERSION}:refs/tags/v${BRIDGE_VERSION}" \
 && git checkout -q "v${BRIDGE_VERSION}" && test "$(git rev-parse HEAD)" = "${BRIDGE_COMMIT}"
# What "make build-nogui" runs, without the launcher (it only installs updates). go.sum verifies every library.
RUN make gofiles && P=github.com/ProtonMail/proton-bridge/v3/internal/constants \
 && CGO_ENABLED=1 CGO_LDFLAGS="-lfido2 -lcbor -lssl -lcrypto" go build -trimpath -o /out/bridge \
    -ldflags "-s -w -X $P.Version=${BRIDGE_VERSION}+git -X $P.Revision=${BRIDGE_COMMIT} -X $P.Tag=v${BRIDGE_VERSION} -X $P.BuildEnv=dev -X '$P.FullAppName=Proton Mail Bridge'" \
    ./cmd/Desktop-Bridge/ \
 && cp LICENSE /out/LICENSE
