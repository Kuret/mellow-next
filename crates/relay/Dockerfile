# Build with scripts/relay-image.sh. Its context contains only the static
# Linux executable and the empty data directory for a fresh named volume.
FROM scratch
COPY --chown=65532:65532 rootfs/ /
COPY --chmod=0555 mellow-relay /mellow-relay
USER 65532:65532
WORKDIR /data
EXPOSE 8443/tcp
VOLUME ["/data"]
ENTRYPOINT ["/mellow-relay"]
CMD ["serve-direct", "/data/relay"]
