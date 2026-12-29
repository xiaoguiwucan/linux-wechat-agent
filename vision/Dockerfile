FROM ubuntu:24.04 AS server
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
RUN curl -fLSs --retry 3 https://github.com/ggml-org/llama.cpp/releases/download/b9000/llama-b9000-bin-ubuntu-x64.tar.gz -o /tmp/llama.tgz \
 && echo "4cd8ffbb0425c49c50b56ff6b3d0a9add9ad1ae469611b9edd038e20d6cdab36  /tmp/llama.tgz" | sha256sum -c - \
 && mkdir /opt/llama && tar -xzf /tmp/llama.tgz -C /opt/llama --strip-components=1 \
 && test -x /opt/llama/llama-server
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends libgomp1 && rm -rf /var/lib/apt/lists/*
COPY --from=server /opt/llama /opt/llama
ENV LD_LIBRARY_PATH=/opt/llama
USER 65534:65534
ENTRYPOINT ["/opt/llama/llama-server"]
