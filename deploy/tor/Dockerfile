# Service Tor de Mycel : l'application et l'API joignables en .onion.
FROM alpine:3.22
RUN apk add --no-cache tor && mkdir -p /var/lib/tor/mycel && chown -R tor /var/lib/tor && chmod 700 /var/lib/tor/mycel
COPY torrc /etc/tor/torrc
USER tor
CMD ["tor", "-f", "/etc/tor/torrc"]
