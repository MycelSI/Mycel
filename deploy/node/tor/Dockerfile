# Pont Tor du nœud Mycel.
FROM alpine:3.22
RUN apk add --no-cache tor \
 && mkdir -p /var/lib/tor /run/mycel \
 && chown -R tor /var/lib/tor /run/mycel && chmod 700 /var/lib/tor
COPY torrc /etc/tor/torrc
USER tor
# Le dossier de Tor reste privé (clés du pont) : seule l'empreinte, publique, est recopiée pour
# le relais (volume partagé /run/mycel).
CMD ["sh", "-c", "(while [ ! -s /var/lib/tor/fingerprint ]; do sleep 2; done; cat /var/lib/tor/fingerprint > /run/mycel/fingerprint; chmod 644 /run/mycel/fingerprint) & exec tor -f /etc/tor/torrc"]
