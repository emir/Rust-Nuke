FROM rust:1.101-slim AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked && cp "$(find target/release -maxdepth 1 -name rust-nuke -type f)" /rust-nuke

FROM debian:stable-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 nuke && mkdir /data && chown nuke /data
COPY --from=build /rust-nuke /usr/local/bin/rust-nuke
USER nuke
# SQLite rebuilds the data file next to it, so that /data is the only place written to.
ENV RUSTNUKE_ADDR=0.0.0.0:8080 RUSTNUKE_DATA=/data SQLITE_TMPDIR=/data
VOLUME /data
EXPOSE 8080
CMD ["rust-nuke"]
