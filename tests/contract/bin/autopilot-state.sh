#!/bin/sh
# Shim de contrato: expõe o subcomando Rust com o nome do script original.
exec "${AUTOPILOT_BIN:?defina AUTOPILOT_BIN}" state "$@"
