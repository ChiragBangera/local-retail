# NSIS's makensis for building the Windows setup .exe on a Mac (scripts/build-windows-on-mac.sh).
# Homebrew's makensis 3.13 crashes on NSIS's own StrFunc library on macOS, so it runs here.
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends nsis \
 && rm -rf /var/lib/apt/lists/*
