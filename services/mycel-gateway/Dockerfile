# Passerelle Mycel. Contexte de build : la racine du dépôt.
#   docker compose up --build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p mycel-gateway

# Image minimale : pas de shell, pas de gestionnaire de paquets, utilisateur non-root.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/mycel-gateway /usr/local/bin/mycel-gateway
EXPOSE 8080
USER nonroot
ENTRYPOINT ["/usr/local/bin/mycel-gateway"]
