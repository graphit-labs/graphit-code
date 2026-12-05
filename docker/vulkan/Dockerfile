# Vulkan build environment for `cargo xtask vulkan`: the Linux release toolchain (gcc 13 and the
# LunarG Vulkan SDK with glslc, headers and SPIRV-Headers) for hosts without the SDK. Mesa's
# lavapipe (software Vulkan) lets tests load the Vulkan backend without a GPU. It also builds and
# packages releases for the container image (python3 for the Ladybug build, nodejs for
# scripts/package-release.sh).
FROM ubuntu:24.04

# Optional Ubuntu mirror (`UBUNTU_MIRROR=http://br.archive.ubuntu.com/ubuntu cargo xtask vulkan …`).
ARG UBUNTU_MIRROR
RUN if [ -n "$UBUNTU_MIRROR" ]; then \
      sed -i -E "s#https?://(archive|security)\.ubuntu\.com/ubuntu/?#${UBUNTU_MIRROR}#" \
        /etc/apt/sources.list.d/ubuntu.sources; \
    fi \
 && apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ca-certificates g++ make cmake clang llvm libclang-dev libssl-dev pkg-config \
      protobuf-compiler libprotobuf-dev patchelf git xz-utils zstd python3 nodejs \
      libvulkan-dev mesa-vulkan-drivers \
 && rm -rf /var/lib/apt/lists/*

# LunarG Vulkan SDK (glslc, headers, SPIRV-Headers); the SHA-256 is LunarG's published digest.
# Its loader is not installed where CMake looks; libvulkan-dev above provides the link library.
ARG VULKAN_SDK_VERSION=1.4.363.1
ADD --checksum=sha256:b7867d8ca658563813af666f34b93db87f1b1c7d9d69d97e924c210c7ba33eb8 \
    https://sdk.lunarg.com/sdk/download/${VULKAN_SDK_VERSION}/linux/vulkansdk-linux-x86_64-${VULKAN_SDK_VERSION}.tar.xz \
    /tmp/vulkan-sdk.tar.xz
RUN mkdir -p /opt/vulkan-sdk \
 && tar -xJf /tmp/vulkan-sdk.tar.xz -C /opt/vulkan-sdk --strip-components=1 \
 && rm /tmp/vulkan-sdk.tar.xz

ENV VULKAN_SDK=/opt/vulkan-sdk/x86_64 \
    PATH=/opt/vulkan-sdk/x86_64/bin:$PATH
