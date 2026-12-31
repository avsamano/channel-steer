# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv

# Build stage: compile on the build machine for whichever processor the image is for.
FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.6.1 AS xx
FROM --platform=$BUILDPLATFORM rust:1-alpine AS build
COPY --from=xx / /
RUN apk add --no-cache clang lld musl-dev
WORKDIR /src
ARG TARGETPLATFORM
RUN xx-apk add --no-cache musl-dev gcc
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN xx-cargo build --release --locked --target-dir /out \
 && cp /out/$(xx-cargo --print-target-triple)/release/channel-steer /channel-steer \
 && xx-verify --static /channel-steer

# Final stage: the program, plus ffmpeg for the optional video check.
FROM alpine:3
RUN apk add --no-cache ffmpeg su-exec tzdata && mkdir -p /data
COPY --from=build /channel-steer /usr/local/bin/channel-steer
COPY LICENSE THIRD-PARTY-LICENSES.txt /usr/share/licenses/channel-steer/
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh

LABEL org.opencontainers.image.title="channel-steer" \
      org.opencontainers.image.description="Send Jellyfin viewers of the same broadcast to one shared Dispatcharr stream" \
      org.opencontainers.image.source="https://github.com/avsamano/channel-steer" \
      org.opencontainers.image.licenses="AGPL-3.0-only"

# The settings a person fills in when creating the container. Only required ones may be blank
# here, because some Docker apps refuse to create a container with a blank value.
ENV DISPATCHARR_URL="" \
    DISPATCHARR_API_KEY="" \
    MODE="log" \
    VERIFY="false" \
    EVENT_CHANNELS="0" \
    CHANNEL_ORDER="false" \
    HIDE_EMPTY="false" \
    HIDE_OTHER_LOCALS="false" \
    LIST_PROGRAMS_ONCE="false" \
    REFRESH_GUIDE="false" \
    CHECK_CHANNELS="false" \
    CLOSE_ABANDONED="off" \
    LINEUP_PATH="/hdhr/lineup.json" \
    TZ="Etc/UTC" \
    PUID="1000" \
    PGID="1000"

EXPOSE 9292
VOLUME ["/data"]
HEALTHCHECK CMD ["channel-steer", "health"]
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["channel-steer"]
