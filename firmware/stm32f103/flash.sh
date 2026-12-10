#!/usr/bin/env bash
exec openocd \
    -f interface/stlink.cfg \
    -f target/stm32f1x.cfg \
    -c "adapter speed 1000" \
    -c "program {$1} verify reset exit"
