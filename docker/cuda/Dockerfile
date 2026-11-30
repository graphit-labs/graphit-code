# CUDA build environment for `cargo xtask cuda`: the Linux release toolchain (CUDA 12.9.1,
# gcc 13) on a glibc that CUDA 12.9 supports, so CUDA builds work on any newer host distro.
# It also builds and packages CPU releases for the container image (python3 for the Ladybug
# build, nodejs for scripts/package-release.sh).
FROM ubuntu:24.04

# Optional Ubuntu mirror (`UBUNTU_MIRROR=http://br.archive.ubuntu.com/ubuntu cargo xtask cuda …`).
ARG UBUNTU_MIRROR
RUN if [ -n "$UBUNTU_MIRROR" ]; then \
      sed -i -E "s#https?://(archive|security)\.ubuntu\.com/ubuntu/?#${UBUNTU_MIRROR}#" \
        /etc/apt/sources.list.d/ubuntu.sources; \
    fi \
 && apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ca-certificates g++ make cmake clang llvm libclang-dev libssl-dev pkg-config \
      protobuf-compiler libprotobuf-dev patchelf git xz-utils python3 nodejs \
 && rm -rf /var/lib/apt/lists/*

# NVIDIA redistributable archives; versions and SHA-256 from redistrib_12.9.1.json.
ARG REDIST=https://developer.download.nvidia.com/compute/cuda/redist
ADD --checksum=sha256:7a1a5b652e5ef85c82b721d10672fc9a2dbaab44e9bd3c65a69517bf53998c35 \
    ${REDIST}/cuda_nvcc/linux-x86_64/cuda_nvcc-linux-x86_64-12.9.86-archive.tar.xz /tmp/cuda/
ADD --checksum=sha256:1f6ad42d4f530b24bfa35894ccf6b7209d2354f59101fd62ec4a6192a184ce99 \
    ${REDIST}/cuda_cudart/linux-x86_64/cuda_cudart-linux-x86_64-12.9.79-archive.tar.xz /tmp/cuda/
ADD --checksum=sha256:8b1a5095669e94f2f9afd7715533314d418179e9452be61e2fde4c82a3e542aa \
    ${REDIST}/cuda_cccl/linux-x86_64/cuda_cccl-linux-x86_64-12.9.27-archive.tar.xz /tmp/cuda/
ADD --checksum=sha256:546addc4a9d82b8f23aa9ba9274b6bc0429a63008a31c759884ac24880796057 \
    ${REDIST}/libcublas/linux-x86_64/libcublas-linux-x86_64-12.9.1.4-archive.tar.xz /tmp/cuda/
RUN mkdir -p /opt/cuda \
 && for archive in /tmp/cuda/*.tar.xz; do tar -xJf "$archive" -C /opt/cuda --strip-components=1; done \
 && rm -rf /tmp/cuda \
 && ln -s lib /opt/cuda/lib64 \
 && echo /opt/cuda/lib > /etc/ld.so.conf.d/cuda.conf && ldconfig

ENV CUDA_PATH=/opt/cuda \
    PATH=/opt/cuda/bin:$PATH \
    CMAKE_CUDA_ARCHITECTURES="75-real;80-real;86-real;89-real;90-virtual"
