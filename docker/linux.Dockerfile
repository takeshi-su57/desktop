# Builds and tests the app for Linux without installing anything on the host:
# scripts/linux.sh <command>
FROM node:26-bookworm AS node

FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo \
    PLAYWRIGHT_BROWSERS_PATH=/opt/browsers PATH=/opt/cargo/bin:$PATH
COPY docker/linux-packages.txt /tmp/
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git $(cat /tmp/linux-packages.txt) \
 && rm -rf /var/lib/apt/lists/*
COPY --from=node /usr/local/bin/node /usr/local/bin/
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
 && curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal -c rustfmt -c clippy \
 && npx -y playwright-core@1.66.0 install --with-deps chromium \
 && chmod -R a+rwX /opt/cargo /opt/rustup
