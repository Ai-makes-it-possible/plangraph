# One disposable GitHub Actions job per container.
FROM ghcr.io/actions/actions-runner:2.339.1@sha256:c42d2486c3e48af611257202bf1616cceaa916d5b56d5a1c84a5a138d206e84f
COPY --from=ghcr.io/astral-sh/uv:0.14.0@sha256:63f073253f2826c7776cfd6072c08003422c4ada0ed87c7edc734ad2358f2c7f /uv /usr/local/bin/uv
USER root
# The upstream image grants passwordless sudo and Docker group membership.
RUN rm -rf /etc/sudoers.d /etc/sudoers && gpasswd -d runner sudo && gpasswd -d runner docker
USER runner
ENTRYPOINT ["/home/runner/bin/Runner.Listener", "run", "--once"]
