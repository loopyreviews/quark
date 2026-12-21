# A small HTTP service. Build it for the cluster's architecture (quark node list shows it):
#
#   docker buildx build --platform linux/arm64,linux/amd64 -t hello:1 \
#       --output type=oci,dest=hello.tar .
#   quark image push ada/hello:1 --from hello.tar
FROM python:3.12-slim
WORKDIR /app
COPY app.py /app/
ENV PYTHONUNBUFFERED=1 PORT=8080
# Any user works: the service writes nothing to disk.
USER 65534
EXPOSE 8080
ENTRYPOINT ["python", "/app/app.py"]
