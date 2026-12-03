# Nœud Mycel en conteneur (serveur Mycel, derrière Caddy) : binaire statique, voir crates/mycel-node.
FROM alpine:3.22
# /data à l'utilisateur du nœud : le volume en hérite (identifiant du nœud).
RUN apk add --no-cache ca-certificates && mkdir /data && chown 65534 /data
COPY mycel-node /usr/local/bin/mycel-node
USER 65534
CMD ["mycel-node", "run"]
