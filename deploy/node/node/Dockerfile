# Relais WebSocket du nœud Mycel (binaire statique, voir crates/mycel-node).
FROM alpine:3.22
# Certificats racine : « mycel-node status » interroge Mycel en HTTPS.
RUN apk add --no-cache ca-certificates
COPY mycel-node /usr/local/bin/mycel-node
CMD ["mycel-node", "serve"]
