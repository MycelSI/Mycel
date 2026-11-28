# Passerelle Mycel. Contexte de build : la racine du dépôt.
#   docker compose up --build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p mycel-gateway
# Dossier des soldes, à l'utilisateur nonroot (65532) : le volume Docker en hérite.
RUN mkdir -p /data

# Image minimale : pas de shell, pas de gestionnaire de paquets, utilisateur non-root.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/mycel-gateway /usr/local/bin/mycel-gateway
COPY --from=build --chown=65532:65532 /data /data
ENV MYCEL_DATA_DIR=/data
VOLUME /data
EXPOSE 8080
USER nonroot
ENTRYPOINT ["/usr/local/bin/mycel-gateway"]
