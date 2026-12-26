# Only CONNECT to named HTTPS destinations after checking their DNS addresses.
FROM ubuntu/squid@sha256:6a097f68bae708cedbabd6188d68c7e2e7a38cedd05a176e1cc0ba29e3bbe029
USER root
COPY <<'CONF' /etc/squid/squid.conf
http_port 3128
visible_hostname proxy
include /etc/squid/allowed-hosts.conf
acl blocked dst 0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.168.0.0/16 224.0.0.0/4 240.0.0.0/4 ::/128 ::1/128 fc00::/7 fe80::/10 ff00::/8
acl resolved dst 0.0.0.0/0 ::/0
acl tls_port port 443
acl CONNECT method CONNECT
http_access deny !CONNECT
http_access deny !tls_port
http_access deny !allowed
http_access deny blocked
http_access allow resolved
http_access deny all
cache deny all
cache_log /dev/null
access_log none
pid_filename none
shutdown_lifetime 1 seconds
CONF

ARG ALLOWED_HOSTS
RUN test -n "$ALLOWED_HOSTS" && printf 'acl allowed dstdomain -n %s\n' "$ALLOWED_HOSTS" > /etc/squid/allowed-hosts.conf
USER proxy
RUN squid -k parse -f /etc/squid/squid.conf
ENTRYPOINT ["squid", "-N", "-f", "/etc/squid/squid.conf"]
