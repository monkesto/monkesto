# Get started with a build env with Rust nightly
FROM rustlang/rust:nightly-trixie AS builder

RUN curl -fsSL https://deb.nodesource.com/setup_26.x | bash - \
    && apt-get install -y nodejs protobuf-compiler clang mold

# Make an /app dir, which everything will eventually live in
RUN mkdir -p /app
WORKDIR /app

RUN npm install tailwindcss @tailwindcss/cli

COPY . .

# Build the app
RUN npx @tailwindcss/cli -i ./style/input.css -o ./target/site/pkg/monkesto.css --minify
RUN npm ci && npm run build:expense
RUN cargo build --release

FROM debian:trixie-slim AS runtime
WORKDIR /app
RUN apt-get update -y \
    && apt-get install -y --no-install-recommends openssl ca-certificates mdbtools sqlite3 \
    && apt-get autoremove -y \
    && apt-get clean -y \
    && rm -rf /var/lib/apt/lists/*

# Copy the server binary to the /app directory
COPY --from=builder /app/target/release/monkesto /app/

# /target/site contains our JS/WASM/CSS, etc.
COPY --from=builder /app/target/site /app/site

# Copy Cargo.toml if it’s needed at runtime
COPY --from=builder /app/Cargo.toml /app/

# Set any required env variables
ENV RUST_LOG="info"
ENV SITE_ADDR="0.0.0.0:8080"
ENV SITE_ROOT="site"
EXPOSE 8080

# Run the server
CMD ["/app/monkesto"]
