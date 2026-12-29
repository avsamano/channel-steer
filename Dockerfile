# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv

# Build stage: install the app into Python's folder.
FROM python:3.12-slim-bookworm AS build
COPY pyproject.toml README.md /src/
COPY channel_steer /src/channel_steer
RUN pip install --no-cache-dir /src

# Final stage: plain Debian with that Python copied in. Starting from Debian rather
# than the Python image keeps the Python image's build variables out of the list
# that Docker dashboards show when you create a container.
FROM debian:bookworm-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates netbase tzdata \
      libssl3 libsqlite3-0 libffi8 libbz2-1.0 liblzma5 zlib1g libexpat1 \
      libncursesw6 libreadline8 libuuid1 \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /usr/local /usr/local
RUN ldconfig && mkdir -p /data

COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh

LABEL org.opencontainers.image.title="channel-steer" \
      org.opencontainers.image.description="Send Jellyfin viewers of the same broadcast to one shared Dispatcharr stream" \
      org.opencontainers.image.source="https://github.com/avsamano/channel-steer" \
      org.opencontainers.image.licenses="MIT"

# The settings a person fills in when creating the container.
ENV DISPATCHARR_URL="" \
    DISPATCHARR_API_KEY="" \
    MODE="log" \
    LINEUP_PATH="/hdhr/lineup.json" \
    NEVER_STEER="" \
    TZ="Etc/UTC" \
    PUID="1000" \
    PGID="1000"

EXPOSE 9292
VOLUME ["/data"]
HEALTHCHECK CMD python3 -c "import os,urllib.request as u;u.urlopen('http://127.0.0.1:'+(os.environ.get('PORT') or '9292')+'/healthz',timeout=3)"
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["channel-steer"]
