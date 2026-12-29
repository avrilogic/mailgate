# syntax=docker/dockerfile:1

# One image: one binary that serves the API and the web app. Generated code is
# checked in, so the build needs neither buf nor protoc.
#
#   docker build -t mailgate .
#   docker run --rm -p 8840:8840 -e MAILGATE_DATABASE_URL=… mailgate

# --- Web app: static SvelteKit build -----------------------------------------
FROM --platform=$BUILDPLATFORM node:26-alpine AS webui
WORKDIR /src/webui
COPY webui/package.json webui/package-lock.json webui/.npmrc ./
RUN --mount=type=cache,target=/root/.npm npm ci
COPY webui/ ./
RUN npm run build

# --- Backend: static Go binary with the web app embedded ---------------------
FROM --platform=$BUILDPLATFORM golang:1.27-alpine AS build-go
ARG TARGETOS
ARG TARGETARCH
ARG VERSION=dev
# local: an image older than go.mod asks for fails here, and nothing is
# downloaded behind its back.
ENV CGO_ENABLED=0 GOTOOLCHAIN=local GOWORK=off
WORKDIR /src/backend
COPY backend/go.mod backend/go.sum ./
RUN --mount=type=cache,target=/go/pkg/mod go mod download
COPY backend/ ./
COPY --from=webui /src/webui/build/ ./internal/platform/webui/dist/
RUN --mount=type=cache,target=/go/pkg/mod \
    --mount=type=cache,target=/root/.cache/go-build \
    GOOS=$TARGETOS GOARCH=$TARGETARCH \
    go build -trimpath -ldflags="-s -w -X main.version=$VERSION" -o /out/mailgate ./cmd/mailgate
# The folder for MAILGATE_FILES_DIR. A new named volume takes over its owner.
RUN mkdir -p /out/var/files

# --- Runtime -----------------------------------------------------------------
FROM gcr.io/distroless/static-debian13:nonroot AS go
COPY --from=build-go /out/mailgate /mailgate
COPY --from=build-go --chown=65532:65532 /out/var/ /var/lib/mailgate/
USER nonroot:nonroot
EXPOSE 8840
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD ["/mailgate", "healthcheck"]
ENTRYPOINT ["/mailgate"]
CMD ["serve"]
