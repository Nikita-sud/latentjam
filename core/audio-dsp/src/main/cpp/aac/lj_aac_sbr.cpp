/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Spectral band replication. Not written yet: without it the decoder takes AAC-LC only.
#include "lj_aac.h"

namespace ljaac {

std::unique_ptr<Sbr> Sbr::create(int, int) { return nullptr; }

}  // namespace ljaac
