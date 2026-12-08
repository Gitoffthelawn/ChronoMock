# The container images pypi.yml builds and tries the Linux wheels in, each pinned to the digest of its
# multi-platform index (x64 and arm64). A release then builds with the same compiler, Alpine and
# libgcc_s.so.1 as the pull request before it, and tries the wheels on the same systems.
#
# Nothing is built from this file. pinned.sh beside it prints the image of a stage, and the file exists
# so Dependabot can propose newer digests (.github/dependabot.yml, docker): an image written into a
# `run:` step is one that bot cannot see.

# Builds the date library for musl (python/chronomock/release/build-musl.sh).
FROM rust:alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS musl-build

# Tries the musl wheels on a system with no libgcc_s.so.1 of its own.
FROM python:3.13-alpine@sha256:758d04216452bb905dc25d2c34792b88c111eb4306b754a4cabb655293fca8a5 AS musl-try

# Tries the glibc wheels on glibc 2.34, the oldest their manylinux_2_34 tag promises. Held at 9:
# .github/dependabot.yml ignores its major versions.
FROM almalinux:9@sha256:02df05719ef287ebd0df0a1eedb9172a00bd70703aed7b25660e426b8e0d6047 AS glibc-floor
