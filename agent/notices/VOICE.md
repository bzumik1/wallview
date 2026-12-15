# Voice source notices

Keep these notices and the accompanying licence texts with the source and binary distributions. The versions below identify the source comparisons. Model weights and the Cargo dependencies have separate terms.

## Echo cancellation

WallView adapted the SpeexDSP 1.2 MDF echo canceller in `agent/src/voice/aec/mdf.rs`. See [mdf.c in SpeexDSP 1.2.1](https://github.com/xiph/speexdsp/blob/SpeexDSP-1.2.1/libspeexdsp/mdf.c). The Rust implementation uses proportional partition weights, foreground and background filters, and leak estimation. WallView changed the signal floors, step scaling, regularisation and FFT implementation.

Copyright (C) 2003-2008 Jean-Marc Valin. The three conditions and disclaimer are in [SpeexDSP.txt](SpeexDSP.txt).

## Wake word frontend

WallView ported the [TensorFlow Lite Microfrontend](https://github.com/tensorflow/tensorflow/tree/v2.18.0/tensorflow/lite/experimental/microfrontend/lib) to Rust in `agent/src/voice/wake/frontend.rs`. The port uses fixed dimensions for the panel, Rust buffers and explicit integer wrapping. It computes table coefficients with double precision functions. It retains the 130 values from `log_lut.c`, logarithmic interpolation from `log_scale.c`, and the gain table, interpolation and shrink calculation from `pcan_gain_control_util.c` and `pcan_gain_control.c`. It also implements windowing, the filter bank and noise reduction.

Copyright 2018 The TensorFlow Authors. All Rights Reserved. Licensed under the [Apache License, Version 2.0](TensorFlow-LICENSE.txt).

The fixed-point real FFT follows [KISS FFT 131.1.0](https://github.com/mborgerding/kissfft/tree/131.1.0), the version used by that TensorFlow release. WallView specialised the radix-four butterfly from `kiss_fft.c`, scaling and rounding from `_kiss_fft_guts.h` and real-spectrum split from `kiss_fftr.c` for a 512-point forward transform. See [KISS-FFT.txt](KISS-FFT.txt) for Mark Borgerding's copyright, conditions and disclaimer.

## Wake word inference

WallView adapted the multiplier quantization and rescaling in [TensorFlow Lite's internal kernels](https://github.com/tensorflow/tensorflow/tree/v2.18.0/tensorflow/lite/kernels/internal) (`quantization_util.cc` and `common.h`) for `agent/src/voice/wake/model.rs`. Its scalar Rust routines implement the saturating rounded high product and rounded power-of-two division from [gemmlowp fixedpoint.h](https://github.com/google/gemmlowp/blob/16e8662c34917be0065110bfcd9cc27d30f52fdf/fixedpoint/fixedpoint.h), with explicit handling of the minimum signed integer and nonpositive shifts.

Copyright 2017 The TensorFlow Authors. All Rights Reserved.
Copyright 2015 The Gemmlowp Authors. All Rights Reserved.

Both are licensed under the [Apache License, Version 2.0](TensorFlow-LICENSE.txt).
