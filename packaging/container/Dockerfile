# The container image of irsync (ADR-0055). Built only from the files of a
# published release: packaging/container/image.sh context lays out the
# context (amd64/ and arm64/ from the release's Linux tarballs, volumes/,
# shared/ and this file), and image.sh build builds it for each platform. Nothing is
# compiled and nothing runs here, so a build for arm64 needs no emulation.
#
# The base gives what a static binary needs: CA certificates (irsync checks
# relay and DNS-over-HTTPS servers against them), /etc/passwd with the user
# nonroot (uid 65532) and time zone data. It has no shell. Dependabot moves
# the pinned digest (.github/dependabot.yml).
FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5

# Set by buildx for each platform: amd64 or arm64.
ARG TARGETARCH

COPY --chmod=0755 ${TARGETARCH}/irsync ${TARGETARCH}/fileset /usr/local/bin/
COPY --chmod=0644 ${TARGETARCH}/LICENSE /usr/share/doc/irsync/LICENSE

# /config, /state and /data, empty and owned by the image's user, so a
# named volume mounted there starts out writable for it. Any user may enter
# /data: folders are mounted below it, and with `--user` the daemon is not
# the image's user (#1322).
COPY --chown=65532:65532 --chmod=0700 volumes/ /
COPY --chown=65532:65532 --chmod=0755 shared/ /

# irsync keeps its config in $XDG_CONFIG_HOME/irsync and its state in
# $XDG_STATE_HOME/irsync, so in /config/irsync and /state/irsync here
# (book/src/reference/files-and-state.md).
ENV XDG_CONFIG_HOME=/config \
    XDG_STATE_HOME=/state

# Tells irsync it runs in a container: it then exports only folders mounted
# from outside, whose files outlive the container, and its folder picker
# starts at them (#1199).
ENV IRSYNC_CONTAINER=1

USER 65532:65532
WORKDIR /data

# The web admin panel (ADR-0059), so a NAS's container screen offers to
# map it. The daemon needs no open port.
EXPOSE 8733/tcp

# Docker and a NAS's app screen show the container as healthy while the
# daemon runs and the panel answers (#1322). There is no shell here, so
# irsync checks itself.
HEALTHCHECK --interval=30s --timeout=10s --start-period=60s --start-interval=2s --retries=3 \
    CMD ["/usr/local/bin/irsync", "health"]

# Any irsync command: `docker run IMAGE --version`, `docker exec NAME irsync
# export add ...`. Without one, `irsync serve --setup`: the daemon and the
# panel, set up on the first start (their keys are made because this
# command asks for them, ADR-0046), logging at info level, which docker
# keeps (`docker logs`).
ENTRYPOINT ["/usr/local/bin/irsync"]
CMD ["serve", "--setup", "-vv"]
