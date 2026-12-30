# Where scripts/package-linux.sh builds. Debian 12, because a program built there also starts on every newer system.
FROM debian:12
RUN apt-get update && apt-get install -y --no-install-recommends build-essential ca-certificates curl file git \
        libgtk-3-dev libwebkit2gtk-4.1-dev libxkbcommon-x11-dev pkg-config python3 rpm \
    && rm -rf /var/lib/apt/lists/*
ENV PATH=/root/.cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
