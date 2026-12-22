// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Layer III Huffman tables (ISO/IEC 11172-3 Table B.7) and decoding of the big-values and
//! count1 regions, up to the values' |q|^(4/3). Each table is listed as (codeword, length) for x = 0.., y = 0.. in row order;
//! the unit tests prove every table is a complete prefix code of the standard's size.

use std::sync::OnceLock;

use crate::bits::BitReader;

pub(crate) type Code = (u16, u8);

#[rustfmt::skip]
const T1: [Code; 4] = [(1, 1), (1, 3), (1, 2), (0, 3)];

#[rustfmt::skip]
const T2: [Code; 9] = [
    (1, 1), (2, 3), (1, 6),
    (3, 3), (1, 3), (1, 5),
    (3, 5), (2, 5), (0, 6),
];

#[rustfmt::skip]
const T3: [Code; 9] = [
    (3, 2), (2, 2), (1, 6),
    (1, 3), (1, 2), (1, 5),
    (3, 5), (2, 5), (0, 6),
];

#[rustfmt::skip]
const T5: [Code; 16] = [
    (1, 1), (2, 3), (6, 6), (5, 7),
    (3, 3), (1, 3), (4, 6), (4, 7),
    (7, 6), (5, 6), (7, 7), (1, 8),
    (6, 7), (1, 6), (1, 7), (0, 8),
];

#[rustfmt::skip]
const T6: [Code; 16] = [
    (7, 3), (3, 3), (5, 5), (1, 7),
    (6, 3), (2, 2), (3, 4), (2, 5),
    (5, 4), (4, 4), (4, 5), (1, 6),
    (3, 6), (3, 5), (2, 6), (0, 7),
];

#[rustfmt::skip]
const T7: [Code; 36] = [
    (1, 1), (2, 3), (10, 6), (19, 8), (16, 8), (10, 9),
    (3, 3), (3, 4), (7, 6), (10, 7), (5, 7), (3, 8),
    (11, 6), (4, 5), (13, 7), (17, 8), (8, 8), (4, 9),
    (12, 7), (11, 7), (18, 8), (15, 9), (11, 9), (2, 9),
    (7, 7), (6, 7), (9, 8), (14, 9), (3, 9), (1, 10),
    (6, 8), (4, 8), (5, 9), (3, 10), (2, 10), (0, 10),
];

#[rustfmt::skip]
const T8: [Code; 36] = [
    (3, 2), (4, 3), (6, 6), (18, 8), (12, 8), (5, 9),
    (5, 3), (1, 2), (2, 4), (16, 8), (9, 8), (3, 8),
    (7, 6), (3, 4), (5, 6), (14, 8), (7, 8), (3, 9),
    (19, 8), (17, 8), (15, 8), (13, 9), (10, 9), (4, 10),
    (13, 8), (5, 7), (8, 8), (11, 9), (5, 10), (1, 10),
    (12, 9), (4, 8), (4, 9), (1, 9), (1, 11), (0, 11),
];

#[rustfmt::skip]
const T9: [Code; 36] = [
    (7, 3), (5, 3), (9, 5), (14, 6), (15, 8), (7, 9),
    (6, 3), (4, 3), (5, 4), (5, 5), (6, 6), (7, 8),
    (7, 4), (6, 4), (8, 5), (8, 6), (8, 7), (5, 8),
    (15, 6), (6, 5), (9, 6), (10, 7), (5, 7), (1, 8),
    (11, 7), (7, 6), (9, 7), (6, 7), (4, 8), (1, 9),
    (14, 8), (4, 7), (6, 8), (2, 8), (6, 9), (0, 9),
];

#[rustfmt::skip]
const T10: [Code; 64] = [
    (1, 1), (2, 3), (10, 6), (23, 8), (35, 9), (30, 9), (12, 9), (17, 10),
    (3, 3), (3, 4), (8, 6), (12, 7), (18, 8), (21, 9), (12, 8), (7, 8),
    (11, 6), (9, 6), (15, 7), (21, 8), (32, 9), (40, 10), (19, 9), (6, 9),
    (14, 7), (13, 7), (22, 8), (34, 9), (46, 10), (23, 10), (18, 9), (7, 10),
    (20, 8), (19, 8), (33, 9), (47, 10), (27, 10), (22, 10), (9, 10), (3, 10),
    (31, 9), (22, 9), (41, 10), (26, 10), (21, 11), (20, 11), (5, 10), (3, 11),
    (14, 8), (13, 8), (10, 9), (11, 10), (16, 10), (6, 10), (5, 11), (1, 11),
    (9, 9), (8, 8), (7, 9), (8, 10), (4, 10), (4, 11), (2, 11), (0, 11),
];

#[rustfmt::skip]
const T11: [Code; 64] = [
    (3, 2), (4, 3), (10, 5), (24, 7), (34, 8), (33, 9), (21, 8), (15, 9),
    (5, 3), (3, 3), (4, 4), (10, 6), (32, 8), (17, 8), (11, 7), (10, 8),
    (11, 5), (7, 5), (13, 6), (18, 7), (30, 8), (31, 9), (20, 8), (5, 8),
    (25, 7), (11, 6), (19, 7), (59, 9), (27, 8), (18, 10), (12, 8), (5, 9),
    (35, 8), (33, 8), (31, 8), (58, 9), (30, 9), (16, 10), (7, 9), (5, 10),
    (28, 8), (26, 8), (32, 9), (19, 10), (17, 10), (15, 11), (8, 10), (14, 11),
    (14, 8), (12, 7), (9, 7), (13, 8), (14, 9), (9, 10), (4, 10), (1, 10),
    (11, 8), (4, 7), (6, 8), (6, 9), (6, 10), (3, 10), (2, 10), (0, 10),
];

#[rustfmt::skip]
const T12: [Code; 64] = [
    (9, 4), (6, 3), (16, 5), (33, 7), (41, 8), (39, 9), (38, 9), (26, 9),
    (7, 3), (5, 3), (6, 4), (9, 5), (23, 7), (16, 7), (26, 8), (11, 8),
    (17, 5), (7, 4), (11, 5), (14, 6), (21, 7), (30, 8), (10, 7), (7, 8),
    (17, 6), (10, 5), (15, 6), (12, 6), (18, 7), (28, 8), (14, 8), (5, 8),
    (32, 7), (13, 6), (22, 7), (19, 7), (18, 8), (16, 8), (9, 8), (5, 9),
    (40, 8), (17, 7), (31, 8), (29, 8), (17, 8), (13, 9), (4, 8), (2, 9),
    (27, 8), (12, 7), (11, 7), (15, 8), (10, 8), (7, 9), (4, 9), (1, 10),
    (27, 9), (12, 8), (8, 8), (12, 9), (6, 9), (3, 9), (1, 9), (0, 10),
];

#[rustfmt::skip]
const T13: [Code; 256] = [
    (1, 1), (5, 4), (14, 6), (21, 7), (34, 8), (51, 9), (46, 9), (71, 10),
    (42, 9), (52, 10), (68, 11), (52, 11), (67, 12), (44, 12), (43, 13), (19, 13),
    (3, 3), (4, 4), (12, 6), (19, 7), (31, 8), (26, 8), (44, 9), (33, 9),
    (31, 9), (24, 9), (32, 10), (24, 10), (31, 11), (35, 12), (22, 12), (14, 12),
    (15, 6), (13, 6), (23, 7), (36, 8), (59, 9), (49, 9), (77, 10), (65, 10),
    (29, 9), (40, 10), (30, 10), (40, 11), (27, 11), (33, 12), (42, 13), (16, 13),
    (22, 7), (20, 7), (37, 8), (61, 9), (56, 9), (79, 10), (73, 10), (64, 10),
    (43, 10), (76, 11), (56, 11), (37, 11), (26, 11), (31, 12), (25, 13), (14, 13),
    (35, 8), (16, 7), (60, 9), (57, 9), (97, 10), (75, 10), (114, 11), (91, 11),
    (54, 10), (73, 11), (55, 11), (41, 12), (48, 12), (53, 13), (23, 13), (24, 14),
    (58, 9), (27, 8), (50, 9), (96, 10), (76, 10), (70, 10), (93, 11), (84, 11),
    (77, 11), (58, 11), (79, 12), (29, 11), (74, 13), (49, 13), (41, 14), (17, 14),
    (47, 9), (45, 9), (78, 10), (74, 10), (115, 11), (94, 11), (90, 11), (79, 11),
    (69, 11), (83, 12), (71, 12), (50, 12), (59, 13), (38, 13), (36, 14), (15, 14),
    (72, 10), (34, 9), (56, 10), (95, 11), (92, 11), (85, 11), (91, 12), (90, 12),
    (86, 12), (73, 12), (77, 13), (65, 13), (51, 13), (44, 14), (43, 16), (42, 16),
    (43, 9), (20, 8), (30, 9), (44, 10), (55, 10), (78, 11), (72, 11), (87, 12),
    (78, 12), (61, 12), (46, 12), (54, 13), (37, 13), (30, 14), (20, 15), (16, 15),
    (53, 10), (25, 9), (41, 10), (37, 10), (44, 11), (59, 11), (54, 11), (81, 13),
    (66, 12), (76, 13), (57, 13), (54, 14), (37, 14), (18, 14), (39, 16), (11, 15),
    (35, 10), (33, 10), (31, 10), (57, 11), (42, 11), (82, 12), (72, 12), (80, 13),
    (47, 12), (58, 13), (55, 14), (21, 13), (22, 14), (26, 15), (38, 16), (22, 17),
    (53, 11), (25, 10), (23, 10), (38, 11), (70, 12), (60, 12), (51, 12), (36, 12),
    (55, 13), (26, 13), (34, 13), (23, 14), (27, 15), (14, 15), (9, 15), (7, 16),
    (34, 11), (32, 11), (28, 11), (39, 12), (49, 12), (75, 13), (30, 12), (52, 13),
    (48, 14), (40, 14), (52, 15), (28, 15), (18, 15), (17, 16), (9, 16), (5, 16),
    (45, 12), (21, 11), (34, 12), (64, 13), (56, 13), (50, 13), (49, 14), (45, 14),
    (31, 14), (19, 14), (12, 14), (15, 15), (10, 16), (7, 15), (6, 16), (3, 16),
    (48, 13), (23, 12), (20, 12), (39, 13), (36, 13), (35, 13), (53, 15), (21, 14),
    (16, 14), (23, 17), (13, 15), (10, 15), (6, 15), (1, 17), (4, 16), (2, 16),
    (16, 12), (15, 12), (17, 13), (27, 14), (25, 14), (20, 14), (29, 15), (11, 14),
    (17, 15), (12, 15), (16, 16), (8, 16), (1, 19), (1, 18), (0, 19), (1, 16),
];

#[rustfmt::skip]
const T15: [Code; 256] = [
    (7, 3), (12, 4), (18, 5), (53, 7), (47, 7), (76, 8), (124, 9), (108, 9),
    (89, 9), (123, 10), (108, 10), (119, 11), (107, 11), (81, 11), (122, 12), (63, 13),
    (13, 4), (5, 3), (16, 5), (27, 6), (46, 7), (36, 7), (61, 8), (51, 8),
    (42, 8), (70, 9), (52, 9), (83, 10), (65, 10), (41, 10), (59, 11), (36, 11),
    (19, 5), (17, 5), (15, 5), (24, 6), (41, 7), (34, 7), (59, 8), (48, 8),
    (40, 8), (64, 9), (50, 9), (78, 10), (62, 10), (80, 11), (56, 11), (33, 11),
    (29, 6), (28, 6), (25, 6), (43, 7), (39, 7), (63, 8), (55, 8), (93, 9),
    (76, 9), (59, 9), (93, 10), (72, 10), (54, 10), (75, 11), (50, 11), (29, 11),
    (52, 7), (22, 6), (42, 7), (40, 7), (67, 8), (57, 8), (95, 9), (79, 9),
    (72, 9), (57, 9), (89, 10), (69, 10), (49, 10), (66, 11), (46, 11), (27, 11),
    (77, 8), (37, 7), (35, 7), (66, 8), (58, 8), (52, 8), (91, 9), (74, 9),
    (62, 9), (48, 9), (79, 10), (63, 10), (90, 11), (62, 11), (40, 11), (38, 12),
    (125, 9), (32, 7), (60, 8), (56, 8), (50, 8), (92, 9), (78, 9), (65, 9),
    (55, 9), (87, 10), (71, 10), (51, 10), (73, 11), (51, 11), (70, 12), (30, 12),
    (109, 9), (53, 8), (49, 8), (94, 9), (88, 9), (75, 9), (66, 9), (122, 10),
    (91, 10), (73, 10), (56, 10), (42, 10), (64, 11), (44, 11), (21, 11), (25, 12),
    (90, 9), (43, 8), (41, 8), (77, 9), (73, 9), (63, 9), (56, 9), (92, 10),
    (77, 10), (66, 10), (47, 10), (67, 11), (48, 11), (53, 12), (36, 12), (20, 12),
    (71, 9), (34, 8), (67, 9), (60, 9), (58, 9), (49, 9), (88, 10), (76, 10),
    (67, 10), (106, 11), (71, 11), (54, 11), (38, 11), (39, 12), (23, 12), (15, 12),
    (109, 10), (53, 9), (51, 9), (47, 9), (90, 10), (82, 10), (58, 10), (57, 10),
    (48, 10), (72, 11), (57, 11), (41, 11), (23, 11), (27, 12), (62, 13), (9, 12),
    (86, 10), (42, 9), (40, 9), (37, 9), (70, 10), (64, 10), (52, 10), (43, 10),
    (70, 11), (55, 11), (42, 11), (25, 11), (29, 12), (18, 12), (11, 12), (11, 13),
    (118, 11), (68, 10), (30, 9), (55, 10), (50, 10), (46, 10), (74, 11), (65, 11),
    (49, 11), (39, 11), (24, 11), (16, 11), (22, 12), (13, 12), (14, 13), (7, 13),
    (91, 11), (44, 10), (39, 10), (38, 10), (34, 10), (63, 11), (52, 11), (45, 11),
    (31, 11), (52, 12), (28, 12), (19, 12), (14, 12), (8, 12), (9, 13), (3, 13),
    (123, 12), (60, 11), (58, 11), (53, 11), (47, 11), (43, 11), (32, 11), (22, 11),
    (37, 12), (24, 12), (17, 12), (12, 12), (15, 13), (10, 13), (2, 12), (1, 13),
    (71, 12), (37, 11), (34, 11), (30, 11), (28, 11), (20, 11), (17, 11), (26, 12),
    (21, 12), (16, 12), (10, 12), (6, 12), (8, 13), (6, 13), (2, 13), (0, 13),
];

/// Tables 16 to 23 share these codewords and differ in linbits.
#[rustfmt::skip]
const T16: [Code; 256] = [
    (1, 1), (5, 4), (14, 6), (44, 8), (74, 9), (63, 9), (110, 10), (93, 10),
    (172, 11), (149, 11), (138, 11), (242, 12), (225, 12), (195, 12), (376, 13), (17, 9),
    (3, 3), (4, 4), (12, 6), (20, 7), (35, 8), (62, 9), (53, 9), (47, 9),
    (83, 10), (75, 10), (68, 10), (119, 11), (201, 12), (107, 11), (207, 12), (9, 8),
    (15, 6), (13, 6), (23, 7), (38, 8), (67, 9), (58, 9), (103, 10), (90, 10),
    (161, 11), (72, 10), (127, 11), (117, 11), (110, 11), (209, 12), (206, 12), (16, 9),
    (45, 8), (21, 7), (39, 8), (69, 9), (64, 9), (114, 10), (99, 10), (87, 10),
    (158, 11), (140, 11), (252, 12), (212, 12), (199, 12), (387, 13), (365, 13), (26, 10),
    (75, 9), (36, 8), (68, 9), (65, 9), (115, 10), (101, 10), (179, 11), (164, 11),
    (155, 11), (264, 12), (246, 12), (226, 12), (395, 13), (382, 13), (362, 13), (9, 9),
    (66, 9), (30, 8), (59, 9), (56, 9), (102, 10), (185, 11), (173, 11), (265, 12),
    (142, 11), (253, 12), (232, 12), (400, 13), (388, 13), (378, 13), (445, 14), (16, 10),
    (111, 10), (54, 9), (52, 9), (100, 10), (184, 11), (178, 11), (160, 11), (133, 11),
    (257, 12), (244, 12), (228, 12), (217, 12), (385, 13), (366, 13), (715, 14), (10, 10),
    (98, 10), (48, 9), (91, 10), (88, 10), (165, 11), (157, 11), (148, 11), (261, 12),
    (248, 12), (407, 13), (397, 13), (372, 13), (380, 13), (889, 15), (884, 15), (8, 10),
    (85, 10), (84, 10), (81, 10), (159, 11), (156, 11), (143, 11), (260, 12), (249, 12),
    (427, 13), (401, 13), (392, 13), (383, 13), (727, 14), (713, 14), (708, 14), (7, 10),
    (154, 11), (76, 10), (73, 10), (141, 11), (131, 11), (256, 12), (245, 12), (426, 13),
    (406, 13), (394, 13), (384, 13), (735, 14), (359, 13), (710, 14), (352, 13), (11, 11),
    (139, 11), (129, 11), (67, 10), (125, 11), (247, 12), (233, 12), (229, 12), (219, 12),
    (393, 13), (743, 14), (737, 14), (720, 14), (885, 15), (882, 15), (439, 14), (4, 10),
    (243, 12), (120, 11), (118, 11), (115, 11), (227, 12), (223, 12), (396, 13), (746, 14),
    (742, 14), (736, 14), (721, 14), (712, 14), (706, 14), (223, 13), (436, 14), (6, 11),
    (202, 12), (224, 12), (222, 12), (218, 12), (216, 12), (389, 13), (386, 13), (381, 13),
    (364, 13), (888, 15), (443, 14), (707, 14), (440, 14), (437, 14), (1728, 16), (4, 11),
    (747, 14), (211, 12), (210, 12), (208, 12), (370, 13), (379, 13), (734, 14), (723, 14),
    (714, 14), (1735, 16), (883, 15), (877, 15), (876, 15), (3459, 17), (865, 15), (2, 11),
    (377, 13), (369, 13), (102, 11), (187, 12), (726, 14), (722, 14), (358, 13), (711, 14),
    (709, 14), (866, 15), (1734, 16), (871, 15), (3458, 17), (870, 15), (434, 14), (0, 11),
    (12, 9), (10, 8), (7, 8), (11, 9), (10, 9), (17, 10), (11, 10), (9, 10),
    (13, 11), (12, 11), (10, 11), (7, 11), (5, 11), (3, 11), (1, 11), (3, 8),
];

/// Tables 24 to 31 share these codewords and differ in linbits.
#[rustfmt::skip]
const T24: [Code; 256] = [
    (15, 4), (13, 4), (46, 6), (80, 7), (146, 8), (262, 9), (248, 9), (434, 10),
    (426, 10), (669, 11), (653, 11), (649, 11), (621, 11), (517, 11), (1032, 12), (88, 9),
    (14, 4), (12, 4), (21, 5), (38, 6), (71, 7), (130, 8), (122, 8), (216, 9),
    (209, 9), (198, 9), (327, 10), (345, 10), (319, 10), (297, 10), (279, 10), (42, 8),
    (47, 6), (22, 5), (41, 6), (74, 7), (68, 7), (128, 8), (120, 8), (221, 9),
    (207, 9), (194, 9), (182, 9), (340, 10), (315, 10), (295, 10), (541, 11), (18, 7),
    (81, 7), (39, 6), (75, 7), (70, 7), (134, 8), (125, 8), (116, 8), (220, 9),
    (204, 9), (190, 9), (178, 9), (325, 10), (311, 10), (293, 10), (271, 10), (16, 7),
    (147, 8), (72, 7), (69, 7), (135, 8), (127, 8), (118, 8), (112, 8), (210, 9),
    (200, 9), (188, 9), (352, 10), (323, 10), (306, 10), (285, 10), (540, 11), (14, 7),
    (263, 9), (66, 7), (129, 8), (126, 8), (119, 8), (114, 8), (214, 9), (202, 9),
    (192, 9), (180, 9), (341, 10), (317, 10), (301, 10), (281, 10), (262, 10), (12, 7),
    (249, 9), (123, 8), (121, 8), (117, 8), (113, 8), (215, 9), (206, 9), (195, 9),
    (185, 9), (347, 10), (330, 10), (308, 10), (291, 10), (272, 10), (520, 11), (10, 7),
    (435, 10), (115, 8), (111, 8), (109, 8), (211, 9), (203, 9), (196, 9), (187, 9),
    (353, 10), (332, 10), (313, 10), (298, 10), (283, 10), (531, 11), (381, 11), (17, 8),
    (427, 10), (212, 9), (208, 9), (205, 9), (201, 9), (193, 9), (186, 9), (177, 9),
    (169, 9), (320, 10), (303, 10), (286, 10), (268, 10), (514, 11), (377, 11), (16, 8),
    (335, 10), (199, 9), (197, 9), (191, 9), (189, 9), (181, 9), (174, 9), (333, 10),
    (321, 10), (305, 10), (289, 10), (275, 10), (521, 11), (379, 11), (371, 11), (11, 8),
    (668, 11), (184, 9), (183, 9), (179, 9), (175, 9), (344, 10), (331, 10), (314, 10),
    (304, 10), (290, 10), (277, 10), (530, 11), (383, 11), (373, 11), (366, 11), (10, 8),
    (652, 11), (346, 10), (171, 9), (168, 9), (164, 9), (318, 10), (309, 10), (299, 10),
    (287, 10), (276, 10), (263, 10), (513, 11), (375, 11), (368, 11), (362, 11), (6, 8),
    (648, 11), (322, 10), (316, 10), (312, 10), (307, 10), (302, 10), (292, 10), (284, 10),
    (269, 10), (261, 10), (512, 11), (376, 11), (370, 11), (364, 11), (359, 11), (4, 8),
    (620, 11), (300, 10), (296, 10), (294, 10), (288, 10), (282, 10), (273, 10), (266, 10),
    (515, 11), (380, 11), (374, 11), (369, 11), (365, 11), (361, 11), (357, 11), (2, 8),
    (1033, 12), (280, 10), (278, 10), (274, 10), (267, 10), (264, 10), (259, 10), (382, 11),
    (378, 11), (372, 11), (367, 11), (363, 11), (360, 11), (358, 11), (356, 11), (0, 8),
    (43, 8), (20, 7), (19, 7), (17, 7), (15, 7), (13, 7), (11, 7), (9, 7),
    (7, 7), (6, 7), (4, 7), (7, 8), (5, 8), (3, 8), (1, 8), (3, 4),
];

/// Count1 table A, indexed by v w x y as a 4-bit number. Table B is the inverted 4-bit value.
#[rustfmt::skip]
pub(crate) const QUAD_A: [Code; 16] = [
    (1, 1), (5, 4), (4, 4), (5, 5), (6, 4), (5, 6), (4, 5), (4, 6),
    (7, 4), (3, 5), (6, 5), (0, 6), (7, 5), (2, 6), (3, 6), (1, 6),
];

/// Table B is the four values themselves, inverted.
const QUAD_B: [Code; 16] = {
    let mut t = [(0, 4); 16];
    let mut i = 0;
    while i < 16 {
        t[i].0 = 15 - i as u16;
        i += 1;
    }
    t
};

/// The codewords and edge size of each big-values table number (0..=15 and the two shared
/// sets); `None` for table 0 (all zero) and the unused 4 and 14.
pub(crate) fn codes(table: usize) -> Option<(&'static [Code], usize)> {
    Some(match table {
        1 => (&T1[..], 2),
        2 => (&T2[..], 3),
        3 => (&T3[..], 3),
        5 => (&T5[..], 4),
        6 => (&T6[..], 4),
        7 => (&T7[..], 6),
        8 => (&T8[..], 6),
        9 => (&T9[..], 6),
        10 => (&T10[..], 8),
        11 => (&T11[..], 8),
        12 => (&T12[..], 8),
        13 => (&T13[..], 16),
        15 => (&T15[..], 16),
        16..=23 => (&T16[..], 16),
        24..=31 => (&T24[..], 16),
        _ => return None,
    })
}

pub(crate) const LINBITS: [u32; 32] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 6, 8, 10, 13, 4, 5, 6, 7, 8, 9, 11,
    13,
];

/// A decoding table: the next `ROOT_BITS` bits index its first entries; a longer code goes on in
/// a sub-table indexed by the `SUB_BITS` bits after them, and so on (no code needs more than two).
///
/// What a whole step uses, the code and the sign bits after it, is known from the entry alone,
/// so the next step need not wait for the values. An entry is, from the low bits: the symbol
/// (8 bits), the bits used (4) and how many of them are signs (3). With `SPECIAL` set it is
/// either a symbol with an escaped value (the sign count is 0 and the rest is read piece by
/// piece), or, with `SUB` set too, the start of a sub-table.
pub(crate) struct Decoder {
    entries: Vec<u16>,
    /// Whole steps, signs included, by the next `ROOT_BITS` bits: see [`Decoder::runs`].
    runs: Box<[u32; 1 << ROOT_BITS]>,
}

const ROOT_BITS: u32 = 10;
const SUB_BITS: u32 = 5;
const SPECIAL: u16 = 0x8000;
const SUB: u16 = 0xC000;
const FOUR: u32 = 1 << 24;
/// Longest codeword of the tables (13).
const MAX_CODE: u32 = 19;

/// What one step decoded.
struct Step {
    symbol: u32,
    /// Bits of the code.
    code: u32,
    /// Bits of the code and, unless `escaped`, the signs.
    used: u32,
    escaped: bool,
}

impl Decoder {
    /// Builds from codewords, which must be a complete prefix code of at most `MAX_CODE` bits.
    /// For table index i `symbol(i)` is the value it decodes to, how many sign bits follow, and
    /// whether a value is escaped.
    /// `pairs`: the symbols are pairs of big values, not quadruples of count1.
    fn build(codes: &[Code], pairs: bool, symbol: impl Fn(usize) -> (u8, u32, bool)) -> Decoder {
        let mut entries = vec![0u16; 1 << ROOT_BITS];
        for (i, &(code, len)) in codes.iter().enumerate() {
            let (code, mut left) = (code as usize, len as u32);
            let (mut start, mut width) = (0usize, ROOT_BITS);
            while left > width {
                left -= width;
                let at = start + ((code >> left) & ((1 << width) - 1));
                if entries[at] == 0 {
                    entries[at] = SUB | entries.len() as u16;
                    entries.resize(entries.len() + (1 << SUB_BITS), 0);
                }
                start = (entries[at] & !SUB) as usize;
                width = SUB_BITS;
            }
            // Every index that begins with what is left of the code.
            let first = start + ((code & ((1 << left) - 1)) << (width - left));
            let (value, signs, escaped) = symbol(i);
            let entry = if escaped {
                SPECIAL | (left as u16) << 8 | value as u16
            } else {
                (signs as u16) << 12 | ((left + signs) as u16) << 8 | value as u16
            };
            entries[first..first + (1 << (width - left))].fill(entry);
        }
        let mut decoder = Decoder {
            entries,
            runs: Box::new([0; 1 << ROOT_BITS]),
        };
        for i in 0..1 << ROOT_BITS {
            decoder.runs[i] = decoder.run(i, pairs);
        }
        decoder
    }

    /// The entry of `runs` for the bits `i`: what decodes from them alone. From the low bits:
    /// four values of five bits each, indices into [`Values::small`] (for the big values that is
    /// one pair and zeros, or two pairs), the bits used (4), and `FOUR` when there are two pairs.
    /// 0 when not even one step fits.
    fn run(&self, i: usize, pairs: bool) -> u32 {
        let mut w = (i as u64) << (64 - ROOT_BITS);
        let (mut entry, mut used) = (0, 0);
        for n in 0..if pairs { 2 } else { 1 } {
            let step = self.decode(w);
            // Codes are prefix-free: one that ends within the known bits is the right one.
            if step.escaped || used + step.used > ROOT_BITS {
                break;
            }
            w <<= step.code;
            let values = if pairs {
                [step.symbol >> 4, step.symbol & 15, 0, 0]
            } else {
                [3, 2, 1, 0].map(|b| step.symbol >> b & 1)
            };
            for (k, v) in values.into_iter().enumerate() {
                if v != 0 {
                    let negative = (w >> 63) as u32;
                    entry |= (negative << 4 | v) << (5 * (2 * n + k));
                    w <<= 1;
                }
            }
            used += step.used;
            entry = entry & 0xF_FFFF | used << 20 | if n == 1 { FOUR } else { 0 };
        }
        entry
    }

    /// The step at the top of `w`; its code takes at most `MAX_CODE` bits.
    #[inline(always)]
    fn decode(&self, w: u64) -> Step {
        let mut e = self.entry((w >> (64 - ROOT_BITS)) as usize);
        let mut before = 0;
        if e & SUB == SUB {
            (e, before) = self.decode_long(e, w);
        }
        let used = (e >> 8) as u32 & 15;
        let signs = (e >> 12) as u32 & 7;
        Step {
            symbol: e as u32 & 0xFF,
            code: before + used - signs,
            used: before + used,
            escaped: e & SPECIAL != 0,
        }
    }

    /// Follows the sub-tables to the entry of a long code; the bits used before that entry's.
    fn decode_long(&self, mut e: u16, w: u64) -> (u16, u32) {
        let mut before = ROOT_BITS;
        loop {
            e = self.entry((e & !SUB) as usize + (w << before >> (64 - SUB_BITS)) as usize);
            if e & SUB != SUB || before >= MAX_CODE {
                return (e, before);
            }
            before += SUB_BITS;
        }
    }

    #[inline(always)]
    fn entry(&self, i: usize) -> u16 {
        self.entries.get(i).copied().unwrap_or(0)
    }
}

struct Tables {
    /// The decoders of the distinct codes; tables that share codewords share the decoder.
    decoders: Vec<Decoder>,
    /// Table number to its decoder; `None` for table 0 and the unused ones.
    big: [Option<u8>; 32],
    /// The count1 tables A and B.
    quads: [Decoder; 2],
}

impl Tables {
    fn big(&self, table: usize) -> Option<&Decoder> {
        let i = (*self.big.get(table)?)?;
        self.decoders.get(i as usize)
    }
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let quad = |i: usize| (i as u8, i.count_ones(), false);
        let mut decoders = Vec::new();
        let mut big = [None; 32];
        for t in 0..32 {
            let Some((c, edge)) = codes(t) else { continue };
            if !matches!(t, 17..=23 | 25..=31) {
                // Tables 16 to 31 escape the value 15.
                decoders.push(Decoder::build(c, true, |i| {
                    let (x, y) = (i / edge, i % edge);
                    let signs = (x != 0) as u32 + (y != 0) as u32;
                    ((x << 4 | y) as u8, signs, t >= 16 && (x == 15 || y == 15))
                }));
            }
            big[t] = Some(decoders.len() as u8 - 1);
        }
        Tables {
            decoders,
            big,
            quads: [
                Decoder::build(&QUAD_A, false, quad),
                Decoder::build(&QUAD_B, false, quad),
            ],
        }
    })
}

/// What a decoded number stands for before its band's gain: |q|^(4/3) with q's sign.
struct Values {
    /// For q = 0..=15, then for 0..=-15.
    small: [f64; 32],
    /// For every q the Huffman data can produce (15 + 2^13 - 1).
    all: [f64; 8207],
}

fn values() -> &'static Values {
    static V: OnceLock<Box<Values>> = OnceLock::new();
    V.get_or_init(|| {
        let power = |i: usize| i as f64 * (i as f64).cbrt();
        Box::new(Values {
            small: std::array::from_fn(|i| if i < 16 { power(i) } else { -power(i - 16) }),
            all: std::array::from_fn(power),
        })
    })
}

impl Values {
    /// The value of `v` with the sign `negative` (0 or 1).
    #[inline(always)]
    fn signed(&self, v: u32, negative: u64) -> f64 {
        let v = self.all[(v as usize).min(self.all.len() - 1)];
        f64::from_bits(v.to_bits() ^ negative << 63)
    }

    /// One value of a pair: for 15 of an escaped one `linbits` more bits, then the sign unless
    /// the value is 0. Takes them from the top of `w` and counts them in `used`.
    #[inline(always)]
    fn read(&self, mut v: u32, linbits: u32, w: &mut u64, used: &mut u32) -> f64 {
        if v == 15 && linbits > 0 {
            v += (*w >> (64 - linbits)) as u32;
            *w <<= linbits;
            *used += linbits;
        }
        let coded = (v != 0) as u32;
        let negative = *w >> 63 & coded as u64;
        *w <<= coded;
        *used += coded;
        self.signed(v, negative)
    }

    /// The four values of an entry of [`Decoder::runs`].
    #[inline(always)]
    fn four(&self, run: u32) -> [f64; 4] {
        [0, 5, 10, 15].map(|at| self.small[(run >> at & 31) as usize])
    }
}

/// Why a granule's Huffman data could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HuffError {
    /// Table 4 or 14, which the standard does not define.
    BadTable,
    /// The big-values region ran past the granule's bits.
    Overrun,
}

/// Decodes the big-values and count1 regions of one granule into `out`: |q|^(4/3) with q's sign
/// for each of the 576 lines. `regions` are the big-values region ends (line indices, ascending,
/// the last one is big_values * 2); `end_bit` is where the granule's part 2 + 3 ends in `br`.
/// Returns the number of lines that may be nonzero (all lines from there on are zero).
pub(crate) fn decode_spectrum(
    br: &mut BitReader,
    end_bit: usize,
    table_select: [u8; 3],
    regions: [usize; 3],
    count1_table_b: bool,
    out: &mut [f64; 576],
) -> Result<usize, HuffError> {
    /// Entries of `runs` that one window of 56 bits serves.
    const RUNS: usize = 5;
    // The longest pair fits one window, too.
    const _: () = assert!(RUNS as u32 * ROOT_BITS <= 56 && MAX_CODE + 2 * (13 + 1) <= 56);
    let (t, values) = (tables(), values());
    // A copy the compiler can keep in registers.
    let mut bits = *br;
    let mut i = 0usize;
    for r in 0..3 {
        let stop = regions[r].min(576);
        if i >= stop {
            continue;
        }
        let sel = table_select[r] as usize;
        if sel == 0 {
            out[i..stop].fill(0.0);
            i = stop;
            continue;
        }
        let Some(dec) = t.big(sel) else {
            return Err(HuffError::BadTable);
        };
        let linbits = LINBITS[sel];
        while i < stop {
            // One or two pairs per look-up while two are left.
            let mut w = bits.window();
            let mut used = 0;
            let mut run = 0;
            for _ in 0..RUNS {
                if i + 4 > stop {
                    break;
                }
                run = dec.runs[(w >> (64 - ROOT_BITS)) as usize];
                if run == 0 {
                    break;
                }
                if let Some(out) = out.get_mut(i..i + 4) {
                    out.copy_from_slice(&values.four(run));
                }
                let n = run >> 20 & 15;
                w <<= n;
                used += n;
                i += if run & FOUR != 0 { 4 } else { 2 };
            }
            bits.used(used);
            if i >= stop || run != 0 && i + 4 <= stop {
                continue;
            }
            // A pair alone, its code of any length: the region's last or one `runs` has not.
            let w = bits.window();
            let step = dec.decode(w);
            let linbits = if step.escaped { linbits } else { 0 };
            let (mut w, mut used) = (w << step.code, step.code);
            out[i] = values.read(step.symbol >> 4, linbits, &mut w, &mut used);
            let y = values.read(step.symbol & 15, linbits, &mut w, &mut used);
            if let Some(out) = out.get_mut(i + 1) {
                *out = y;
            }
            bits.used(used);
            i += 2;
        }
        if bits.pos() > end_bit {
            return Err(HuffError::Overrun);
        }
    }
    // Count1: quadruples until the granule's bits are used up. A quadruple that crosses the end
    // is not part of the data (encoders leave stuffing bits that look like one).
    let quads = &t.quads[count1_table_b as usize].runs;
    let mut pos = bits.pos();
    'count1: while i + 4 <= 576 && pos < end_bit {
        let mut w = bits.window();
        let mut used = 0;
        for _ in 0..RUNS {
            // Every code and its signs fit an entry.
            let run = quads[(w >> (64 - ROOT_BITS)) as usize];
            let n = run >> 20 & 15;
            w <<= n;
            used += n;
            pos += n as usize;
            if pos > end_bit {
                bits.used(used);
                break 'count1;
            }
            if let Some(out) = out.get_mut(i..i + 4) {
                out.copy_from_slice(&values.four(run));
            }
            i += 4;
            if i + 4 > 576 || pos >= end_bit {
                break;
            }
        }
        bits.used(used);
    }
    *br = bits;
    let nonzero = i;
    if let Some(rest) = out.get_mut(i..) {
        rest.fill(0.0);
    }
    Ok(nonzero)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decoding written plainly, bit by bit past the first eight: what the code above must
    /// repeat exactly, damaged and cut data included.
    mod plain {
        use super::super::{codes, Code, HuffError, LINBITS, QUAD_A};
        use crate::bits::BitReader;

        /// A decoding table: the first `ROOT_BITS` bits index `root` directly; longer codes continue in
        /// a binary tree.
        pub(crate) struct Decoder {
            /// Per root index: `(symbol, length)` with length <= ROOT_BITS, or `(node, 0)` to continue.
            root: Vec<(u16, u8)>,
            /// Binary tree nodes; a child with the top bit set is a leaf holding the symbol.
            nodes: Vec<[u16; 2]>,
        }

        const ROOT_BITS: u32 = 8;
        const LEAF: u16 = 0x8000;
        const EMPTY: u16 = 0xFFFF;

        impl Decoder {
            /// Builds from codewords; `symbol(i)` maps a table index to the value it decodes to.
            fn build(codes: &[Code], symbol: impl Fn(usize) -> u16) -> Decoder {
                // A full binary tree first.
                let mut nodes: Vec<[u16; 2]> = vec![[EMPTY, EMPTY]];
                for (i, &(code, len)) in codes.iter().enumerate() {
                    let mut n = 0usize;
                    for b in (0..len).rev() {
                        let bit = ((code as u32 >> b) & 1) as usize;
                        if b == 0 {
                            nodes[n][bit] = LEAF | symbol(i);
                        } else {
                            let next = nodes[n][bit];
                            if next == EMPTY {
                                nodes.push([EMPTY, EMPTY]);
                                let idx = (nodes.len() - 1) as u16;
                                nodes[n][bit] = idx;
                                n = idx as usize;
                            } else {
                                n = (next & !LEAF) as usize;
                            }
                        }
                    }
                }
                // The root lookup: walk ROOT_BITS bits from the root for every prefix.
                let mut root = Vec::with_capacity(1 << ROOT_BITS);
                for prefix in 0..1u32 << ROOT_BITS {
                    let mut n = 0usize;
                    let mut entry = (0u16, 1u8);
                    for depth in 0..ROOT_BITS {
                        let bit = ((prefix >> (ROOT_BITS - 1 - depth)) & 1) as usize;
                        let c = nodes[n][bit];
                        if c == EMPTY {
                            // Not reachable in a complete code; decode as zero.
                            entry = (0, depth as u8 + 1);
                            break;
                        }
                        if c & LEAF != 0 {
                            entry = (c & !LEAF, depth as u8 + 1);
                            break;
                        }
                        n = c as usize;
                        if depth == ROOT_BITS - 1 {
                            entry = (n as u16, 0);
                        }
                    }
                    root.push(entry);
                }
                Decoder { root, nodes }
            }

            /// Decodes one symbol. Bits past the end of the data read as zero, so this always returns.
            #[inline]
            pub(crate) fn decode(&self, br: &mut BitReader) -> u16 {
                let (v, len) = self.root[br.peek(ROOT_BITS) as usize];
                if len > 0 {
                    br.skip(len as u32);
                    return v;
                }
                br.skip(ROOT_BITS);
                let mut n = v as usize;
                // No codeword is longer than 19 bits; the bound only guards against a broken table.
                for _ in 0..24 {
                    let c = self.nodes[n][br.read(1) as usize];
                    if c == EMPTY {
                        return 0;
                    }
                    if c & LEAF != 0 {
                        return c & !LEAF;
                    }
                    n = c as usize;
                }
                0
            }
        }

        /// `decode_spectrum` as it reads: one code, one sign, one bit field at a time.
        pub(crate) fn decode_spectrum(
            br: &mut BitReader,
            end_bit: usize,
            table_select: [u8; 3],
            regions: [usize; 3],
            count1_table_b: bool,
            out: &mut [i32; 576],
        ) -> Result<usize, HuffError> {
            let quad_a = Decoder::build(&QUAD_A, |i| i as u16);
            let mut i = 0usize;
            for r in 0..3 {
                let stop = regions[r].min(576);
                if i >= stop {
                    continue;
                }
                let sel = table_select[r] as usize;
                if sel == 0 {
                    out[i..stop].iter_mut().for_each(|v| *v = 0);
                    i = stop;
                    continue;
                }
                let Some((c, edge)) = codes(sel) else {
                    return Err(HuffError::BadTable);
                };
                let dec = Decoder::build(c, |i| (((i / edge) << 4) | (i % edge)) as u16);
                let linbits = LINBITS[sel];
                while i < stop {
                    let s = dec.decode(br);
                    let mut x = (s >> 4) as i32;
                    let mut y = (s & 15) as i32;
                    if linbits > 0 && x == 15 {
                        x += br.read(linbits) as i32;
                    }
                    if x != 0 && br.bit() {
                        x = -x;
                    }
                    if linbits > 0 && y == 15 {
                        y += br.read(linbits) as i32;
                    }
                    if y != 0 && br.bit() {
                        y = -y;
                    }
                    out[i] = x;
                    if i + 1 < 576 {
                        out[i + 1] = y;
                    }
                    i += 2;
                }
                if br.pos() > end_bit {
                    return Err(HuffError::Overrun);
                }
            }
            // Count1: quadruples until the granule's bits are used up. A quadruple that crosses the end
            // is not part of the data (encoders leave stuffing bits that look like one).
            while i + 4 <= 576 && br.pos() < end_bit {
                let q = if count1_table_b {
                    15 - br.read(4) as u16
                } else {
                    quad_a.decode(br)
                };
                let mut vals = [0i32; 4];
                for (k, v) in vals.iter_mut().enumerate() {
                    if q & (8 >> k) != 0 {
                        *v = if br.bit() { -1 } else { 1 };
                    }
                }
                if br.pos() > end_bit {
                    break;
                }
                out[i..i + 4].copy_from_slice(&vals);
                i += 4;
            }
            let nonzero = i;
            out[i..].iter_mut().for_each(|v| *v = 0);
            Ok(nonzero)
        }
    }

    /// The bits of |q|^(4/3) with q's sign.
    fn value(q: i32) -> u64 {
        let v = q.unsigned_abs() as f64;
        let v = v * v.cbrt();
        (if q < 0 { -v } else { v }).to_bits()
    }

    #[test]
    fn values_are_four_third_powers() {
        let v = &values().all;
        assert_eq!(v[..2], [0.0, 1.0]);
        assert!((v[8] - 16.0).abs() < 1e-12);
        assert!((v[8206] - 8206f64.powf(4.0 / 3.0)).abs() / v[8206] < 1e-15);
    }

    #[test]
    fn every_quadruple_fits_an_entry() {
        for quads in &tables().quads {
            assert!(quads.runs.iter().all(|run| run >> 20 & 15 != 0));
        }
    }

    #[test]
    fn spectrum_agrees_with_the_plain_decoding() {
        let mut seed = 0x05EE_D0F4_u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed >> 16
        };
        let (mut good, mut bad) = (0, 0);
        for round in 0..6000usize {
            // Random bits are valid codes of every table; ones and zeros reach the longest.
            let len = (rnd() % 700) as usize;
            let fill = round % 4;
            let data: Vec<u8> = (0..len)
                .map(|_| match (fill, rnd() % 4) {
                    (1, 0..=2) => 0,
                    (2, 0..=2) => 0xFF,
                    _ => rnd() as u8,
                })
                .collect();
            let start = (rnd() % (len as u64 * 8 + 20)) as usize;
            let end = start + (rnd() % 4096) as usize;
            let select = [0; 3].map(|_| (rnd() % 32) as u8);
            let mut regions = [0; 3].map(|_| (rnd() % 577) as usize & !1);
            regions.sort_unstable();
            if round % 3 == 0 {
                regions = regions.map(|r| r / 8 * 2);
            }
            let table_b = rnd() % 2 == 0;
            let (mut a, mut b) = ([7f64; 576], [7i32; 576]);
            let mut ra = BitReader::at(&data, start);
            let mut rb = BitReader::at(&data, start);
            let x = decode_spectrum(&mut ra, end, select, regions, table_b, &mut a);
            let y = plain::decode_spectrum(&mut rb, end, select, regions, table_b, &mut b);
            assert_eq!(x, y, "round {round}");
            if x.is_ok() {
                assert_eq!(ra.pos(), rb.pos(), "round {round}");
                assert_eq!(a.map(f64::to_bits), b.map(value), "round {round}");
                good += 1;
            } else {
                bad += 1;
            }
        }
        assert!(good > 500 && bad > 500, "{good} good, {bad} bad");
    }

    /// Every table must be a complete prefix code: no codeword is a prefix of another and the
    /// lengths fill the code space exactly (Kraft sum 1).
    fn check_complete(name: &str, codes: &[Code], expected: usize) {
        assert_eq!(codes.len(), expected, "{name}: size");
        let maxlen = codes.iter().map(|c| c.1).max().unwrap() as u32;
        let kraft: u64 = codes.iter().map(|c| 1u64 << (maxlen - c.1 as u32)).sum();
        assert_eq!(kraft, 1u64 << maxlen, "{name}: Kraft sum");
        for (i, a) in codes.iter().enumerate() {
            assert!(
                (a.0 as u32) < (1u32 << a.1),
                "{name}: code {i} wider than its length"
            );
            for (j, b) in codes.iter().enumerate() {
                if i == j {
                    continue;
                }
                if a.1 <= b.1 {
                    assert_ne!(
                        a.0 as u32,
                        (b.0 as u32) >> (b.1 - a.1),
                        "{name}: {i} prefixes {j}"
                    );
                }
            }
        }
    }

    #[test]
    fn tables_are_complete_prefix_codes() {
        for t in 0..32 {
            match codes(t) {
                Some((c, edge)) => check_complete(&format!("table {t}"), c, edge * edge),
                None => assert!(matches!(t, 0 | 4 | 14)),
            }
        }
        check_complete("count1 A", &QUAD_A, 16);
        // Shapes from the standard.
        assert_eq!(codes(1).unwrap().1, 2);
        assert_eq!(codes(3).unwrap().1, 3);
        assert_eq!(codes(6).unwrap().1, 4);
        assert_eq!(codes(9).unwrap().1, 6);
        assert_eq!(codes(12).unwrap().1, 8);
        assert_eq!(codes(13).unwrap().1, 16);
        assert_eq!(LINBITS[23], 13);
        assert_eq!(LINBITS[24], 4);
    }

    /// MSB-first bit writer for building test streams.
    struct W {
        bytes: Vec<u8>,
        bits: usize,
    }
    impl W {
        fn put(&mut self, v: u32, n: u32) {
            for b in (0..n).rev() {
                if self.bits.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                if (v >> b) & 1 != 0 {
                    *self.bytes.last_mut().unwrap() |= 0x80 >> (self.bits % 8);
                }
                self.bits += 1;
            }
        }
    }

    #[test]
    fn decodes_every_symbol_of_every_table() {
        for t in [1usize, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 24] {
            let (c, edge) = codes(t).unwrap();
            let mut w = W {
                bytes: vec![],
                bits: 0,
            };
            for &(code, len) in c {
                w.put(code as u32, len as u32);
            }
            let dec = tables().big(t).unwrap();
            let mut br = BitReader::new(&w.bytes);
            for i in 0..c.len() {
                let step = dec.decode(br.window());
                let s = step.symbol;
                br.used(step.code);
                assert_eq!(step.code, c[i].1 as u32, "table {t} entry {i}: length");
                assert_eq!(
                    s as usize,
                    ((i / edge) << 4) | (i % edge),
                    "table {t} entry {i}"
                );
            }
            assert_eq!(br.pos(), w.bits);
        }
    }

    #[test]
    fn spectrum_with_linbits_signs_and_count1() {
        // Table 16 (linbits 1): (15+1, -3) then table 1 for (1, 0); count1 table B: 0b0101.
        let mut w = W {
            bytes: vec![],
            bits: 0,
        };
        let (c, len) = T16[15 * 16 + 3];
        w.put(c as u32, len as u32);
        w.put(1, 1); // linbits value 1 -> x = 16
        w.put(0, 1); // x sign +
        w.put(1, 1); // y sign -
        let (c, len) = T1[2];
        w.put(c as u32, len as u32);
        w.put(1, 1); // x sign -
        w.put(15 - 0b0101, 4); // quadruple 0 1 0 1 inverted
        w.put(0, 1);
        w.put(1, 1);
        let end = w.bits;
        w.put(0xFFFF, 16); // stuffing past the end
        let mut br = BitReader::new(&w.bytes);
        let mut out = [7f64; 576];
        let n = decode_spectrum(&mut br, end, [16, 1, 0], [2, 4, 4], true, &mut out).unwrap();
        let want = [16, -3, -1, 0, 0, 1, 0, -1].map(value);
        assert_eq!(
            out[..8].iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            want
        );
        assert_eq!(n, 8);
        assert!(out[8..].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn lying_lengths_are_caught() {
        let data = [0xFFu8; 8];
        let mut br = BitReader::new(&data);
        let mut out = [0f64; 576];
        // 288 pairs from 64 bits of data cannot fit.
        let r = decode_spectrum(&mut br, 64, [24, 24, 24], [200, 400, 576], false, &mut out);
        assert_eq!(r, Err(HuffError::Overrun));
        let mut br = BitReader::new(&data);
        let r = decode_spectrum(&mut br, 64, [4, 0, 0], [2, 2, 2], false, &mut out);
        assert_eq!(r, Err(HuffError::BadTable));
    }
}
