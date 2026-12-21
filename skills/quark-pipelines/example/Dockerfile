# The image for every stage of the training pipeline: prepare, train, evaluate and the status page.
#
# Pure Python, no packages, so it builds the same for every architecture. Build it for the
# cluster's nodes (quark node list shows their architecture), for example both at once:
#
#   docker buildx build --platform linux/arm64,linux/amd64 -t moons:1 \
#       --output type=oci,dest=moons.tar .
#   quark image push ada/moons:1 --from moons.tar
FROM python:3.12-slim

# The volume Quark mounts at /data is owned by root, so the stages run as root inside the
# container. Quark runs every container without privilege escalation and with the default
# seccomp profile.
WORKDIR /app
COPY quarkmetrics.py train.py /app/
ENV PYTHONUNBUFFERED=1 DATA_DIR=/data
ENTRYPOINT ["python", "/app/train.py"]
CMD ["train"]
