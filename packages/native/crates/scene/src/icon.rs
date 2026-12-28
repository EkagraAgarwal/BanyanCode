//! The app's icons: pictures made of small lit blocks, like the tree.
//!
//! Every icon is drawn by hand on a 14 by 14 grid. That is exactly 14 pixels, 16 with a pixel of air
//! around it, and 28 or 32 on a screen with twice the pixels, so the common sizes never blur.

use crate::tree::Role;

/// Blocks along each side of an icon.
pub const GRID: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The open session as a tree.
    Grove,
    /// Code as a block city.
    Map,
    Agents,
    Review,
    Terminal,
    /// The session list on the left.
    Sessions,
    /// The chat on the right.
    Chat,
    /// The time machine along the bottom.
    TimeBar,
    Settings,
    Search,
    NewSession,
    Stop,
    Send,
    Folder,
    File,
    Read,
    SearchCode,
    Edit,
    Shell,
    Verify,
    Web,
    /// One agent handing work to others.
    Delegate,
    NeedsYou,
    Error,
    Finished,
    Working,
}

/// What a block is made of. An icon has a body, often a mark on it, and rarely a third part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Body,
    Mark,
    Third,
}

/// How a block catches the light, which falls from above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Light {
    Lit,
    Flat,
    Shade,
}

/// A rectangle of one tone, in whole screen pixels from the icon's top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub part: Part,
    pub light: Light,
}

impl Block {
    fn tone(letter: u8) -> Option<(Part, Light)> {
        Some(match letter {
            b'+' => (Part::Body, Light::Lit),
            b'#' => (Part::Body, Light::Flat),
            b'-' => (Part::Body, Light::Shade),
            b'*' => (Part::Mark, Light::Lit),
            b'o' => (Part::Mark, Light::Flat),
            b'=' => (Part::Mark, Light::Shade),
            b'x' => (Part::Third, Light::Flat),
            _ => return None,
        })
    }
}

impl Icon {
    pub const ALL: [Icon; 26] = [
        Icon::Grove,
        Icon::Map,
        Icon::Agents,
        Icon::Review,
        Icon::Terminal,
        Icon::Sessions,
        Icon::Chat,
        Icon::TimeBar,
        Icon::Settings,
        Icon::Search,
        Icon::NewSession,
        Icon::Stop,
        Icon::Send,
        Icon::Folder,
        Icon::File,
        Icon::Read,
        Icon::SearchCode,
        Icon::Edit,
        Icon::Shell,
        Icon::Verify,
        Icon::Web,
        Icon::Delegate,
        Icon::NeedsYou,
        Icon::Error,
        Icon::Finished,
        Icon::Working,
    ];

    /// The colours of the body, the mark and the third part when the icon is shown in colour.
    /// None takes the colour of the text around it.
    pub fn roles(self) -> [Option<Role>; 3] {
        use Role::*;
        let (body, mark) = match self {
            Icon::Grove => (Some(Foliage), Some(Wood)),
            Icon::Map => (Some(Read), Some(Edit)),
            Icon::Agents | Icon::Delegate => (Some(Agent), Some(Sap)),
            Icon::Review => (None, Some(Edit)),
            Icon::Terminal | Icon::Sessions | Icon::Chat | Icon::TimeBar => (None, Some(Sap)),
            Icon::Settings => (None, None),
            Icon::Search => (None, Some(Wood)),
            Icon::NewSession | Icon::Send => (Some(Edit), None),
            Icon::Stop | Icon::Error => (Some(Error), None),
            Icon::Folder => (Some(Wood), None),
            Icon::File => (None, Some(Read)),
            Icon::Read => (Some(Read), None),
            Icon::SearchCode => (Some(Search), None),
            Icon::Edit => (Some(Edit), Some(Wood)),
            Icon::Shell => (Some(Shell), Some(Sap)),
            Icon::Verify => (Some(Verify), None),
            Icon::Web => (Some(Web), None),
            Icon::NeedsYou => (Some(Attention), None),
            Icon::Finished => (Some(Agent), None),
            Icon::Working => (Some(Sap), None),
        };
        [body, mark, (self == Icon::Review).then_some(Error)]
    }

    /// The picture on a square of `size` screen pixels, as few rectangles that never overlap.
    pub fn blocks(self, size: u32) -> Vec<Block> {
        let art: Vec<&[u8]> = self.art().iter().map(|row| row.as_bytes()).collect();
        let edges = edges(size);
        let mut used = [[false; GRID]; GRID];
        let mut blocks = Vec::new();
        for y in 0..GRID {
            for x in 0..GRID {
                let letter = art[y][x];
                let Some((part, light)) = Block::tone(letter).filter(|_| !used[y][x]) else { continue };
                let same = |x: usize, y: usize, used: &[[bool; GRID]; GRID]| art[y][x] == letter && !used[y][x];
                let right = (x..GRID).find(|&x| !same(x, y, &used)).unwrap_or(GRID);
                let bottom = (y..GRID).find(|&y| !(x..right).all(|x| same(x, y, &used))).unwrap_or(GRID);
                used[y..bottom].iter_mut().for_each(|row| row[x..right].fill(true));
                let (left, top) = (edges[x], edges[y]);
                let (w, h) = (edges[right] - left, edges[bottom] - top);
                if w > 0 && h > 0 {
                    blocks.push(Block { x: left, y: top, w, h, part, light });
                }
            }
        }
        blocks
    }

    /// `+ # -` are the body in light, plain and in shade, `* o =` the mark, `x` the third part.
    fn art(self) -> &'static [&'static str; GRID] {
        match self {
            Icon::Grove => &[
                ".....++++.....",
                "...++####++...",
                "...########...",
                ".++########++.",
                ".############.",
                "+############+",
                "##############",
                "-##--####--##-",
                ".-...*oo=...-.",
                ".o...*oo=...o.",
                ".o...*oo=...o.",
                ".o...*oo=...o.",
                ".....*oo=.....",
                "...*oooooo=...",
            ],
            Icon::Map => &[
                ".....****.....",
                ".....ooo=.....",
                ".....o.o=.....",
                ".....ooo=.++++",
                ".....o.o=.###-",
                "++++.ooo=.#.#-",
                "###-.o.o=.###-",
                "#.#-.ooo=.#.#-",
                "###-.o.o=.###-",
                "#.#-.ooo=.#.#-",
                "###-.ooo=.###-",
                "..............",
                "++++++++++++++",
                "--------------",
            ],
            Icon::Agents => &[
                "....++++++++++",
                "....----------",
                "............--",
                ".++++++++++.--",
                ".##########.--",
                "###..##..##.--",
                "###..##..##.--",
                ".##########.--",
                ".##########.--",
                ".###oooo###...",
                ".##########...",
                ".----------...",
                "....####......",
                "....----......",
            ],
            Icon::Review => &[
                ".++++++++++...",
                ".#........##..",
                ".#..o.....###.",
                ".#..o.......#.",
                ".#ooooo.....#.",
                ".#..o.......#.",
                ".#..o.......#.",
                ".#..........#.",
                ".#..........#.",
                ".#..xxxxx...#.",
                ".#..........#.",
                ".#..........#.",
                ".#..........#.",
                ".------------.",
            ],
            Icon::Terminal => &[
                "++++++++++++++",
                "##############",
                "##############",
                "#............#",
                "#.*..........#",
                "#.oo.........#",
                "#..oo........#",
                "#...oo.......#",
                "#..oo........#",
                "#.oo..ooooo..#",
                "#.=...=====..#",
                "#............#",
                "#............#",
                "--------------",
            ],
            Icon::Sessions => &[
                "++++++++++++++",
                "#oooo#.......#",
                "#oooo#.......#",
                "#o..o#.......#",
                "#oooo#.......#",
                "#oooo#.......#",
                "#o..o#.......#",
                "#oooo#.......#",
                "#oooo#.......#",
                "#o..o#.......#",
                "#oooo#.......#",
                "#oooo#.......#",
                "#oooo#.......#",
                "--------------",
            ],
            Icon::Chat => &[
                "++++++++++++++",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#o..o#",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#o..o#",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#oooo#",
                "#.......#oooo#",
                "--------------",
            ],
            Icon::TimeBar => &[
                "++++++++++++++",
                "#............#",
                "#............#",
                "#............#",
                "#............#",
                "#............#",
                "#............#",
                "#............#",
                "##############",
                "#oo.oooo.oooo#",
                "#oo.oooo.oooo#",
                "#oo.oooo.oooo#",
                "#oo.oooo.oooo#",
                "--------------",
            ],
            Icon::Settings => &[
                ".....++++.....",
                ".++..####..++.",
                ".###+####+###.",
                "..##########..",
                "..###....###..",
                "+###......###+",
                "####......####",
                "####......####",
                "-###......###-",
                "..###....###..",
                "..##########..",
                ".###-####-###.",
                ".--..####..--.",
                ".....----.....",
            ],
            Icon::Search => &[
                "...+++++......",
                "..#######.....",
                ".##-...-##....",
                "##-.....-##...",
                "##.......##...",
                "##.......##...",
                "##+.....+##...",
                ".##+...+##....",
                "..#######.....",
                "...-----oo....",
                "........ooo...",
                ".........ooo..",
                "..........ooo.",
                "...........==.",
            ],
            Icon::NewSession => &[
                ".....++++.....",
                ".....####.....",
                ".....####.....",
                ".....####.....",
                ".....####.....",
                "++++++##++++++",
                "##############",
                "##############",
                "------##------",
                ".....####.....",
                ".....####.....",
                ".....####.....",
                ".....####.....",
                ".....----.....",
            ],
            Icon::Stop => &[
                "..............",
                ".++++++++++++.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".############.",
                ".------------.",
                "..............",
            ],
            Icon::Send => &[
                "......++......",
                ".....+##+.....",
                "....+####+....",
                "...+######+...",
                "..+########+..",
                ".+####..####+.",
                ".###..##..###.",
                ".--...##...--.",
                "......##......",
                "......##......",
                "......##......",
                "......##......",
                "......##......",
                "......--......",
            ],
            Icon::Folder => &[
                "..............",
                ".+++++........",
                ".######.......",
                ".############.",
                ".------------.",
                "++++++++++++++",
                "##############",
                "##############",
                "##############",
                "##############",
                "##############",
                "##############",
                "--------------",
                "..............",
            ],
            Icon::File => &[
                "..+++++++.....",
                "..#######*....",
                "..#######oo...",
                "..#######ooo..",
                "..##########..",
                "..##########..",
                "..#......###..",
                "..##########..",
                "..#......###..",
                "..##########..",
                "..#....#####..",
                "..##########..",
                "..##########..",
                "..----------..",
            ],
            Icon::Read => &[
                "..............",
                ".++++....++++.",
                "+####+..+####+",
                "######++######",
                "#....#--#....#",
                "######--######",
                "#....#--#....#",
                "######--######",
                "#....#--#....#",
                "######--######",
                "######--######",
                "--------------",
                ".....----.....",
                "..............",
            ],
            Icon::SearchCode => &[
                "..............",
                "++++++++++....",
                "..............",
                "++++++........",
                "........***...",
                "++++...ooooo..",
                "......oo...oo.",
                "++++..oo...oo.",
                "......oo...oo.",
                "++++...ooooo..",
                "........==.oo.",
                "++++++......oo",
                ".............=",
                "..............",
            ],
            Icon::Edit => &[
                "..........++..",
                ".........####.",
                "........+#####",
                ".......+#--##-",
                "......+####--.",
                ".....+####--..",
                "....+####--...",
                "...+####--....",
                "..+####--.....",
                "..o###--......",
                ".ooo#--.......",
                ".oooo-........",
                "ooo=..........",
                "o=............",
            ],
            Icon::Shell => &[
                "..............",
                ".++...........",
                ".###..........",
                "..###.........",
                "...###........",
                "....###.......",
                ".....###......",
                "....###.......",
                "...###........",
                "..###.........",
                ".###...*******",
                ".--....ooooooo",
                ".......=======",
                "..............",
            ],
            Icon::Verify => &[
                "......++......",
                "...++####++...",
                ".++########++.",
                ".#########.##.",
                ".########..##.",
                ".#######..###.",
                ".##.###..####.",
                ".##..#..#####.",
                "..##...#####..",
                "..###.######..",
                "...########...",
                "....######....",
                ".....----.....",
                "......--......",
            ],
            Icon::Web => &[
                "....++++++....",
                "..++##..##++..",
                ".##..#..#..##.",
                ".#...#..#...#.",
                "##..##..##..##",
                "##############",
                "#...#....#...#",
                "#...#....#...#",
                "##############",
                "##..##..##..##",
                ".#...#..#...#.",
                ".##..#..#..##.",
                "..--##..##--..",
                "....------....",
            ],
            Icon::Delegate => &[
                ".....++++.....",
                ".....####.....",
                ".....####.....",
                ".....----.....",
                "......##......",
                "......##......",
                ".############.",
                ".#..........#.",
                ".#..........#.",
                "****......****",
                "oooo......oooo",
                "oooo......oooo",
                "====......====",
                "..............",
            ],
            Icon::NeedsYou => &[
                ".++++++++++++.",
                "##############",
                "######..######",
                "######..######",
                "######..######",
                "######..######",
                "######..######",
                "##############",
                "######..######",
                "######..######",
                "--############",
                "..--####------",
                "....###.......",
                "....--........",
            ],
            Icon::Error => &[
                "....++++++....",
                "..++######++..",
                ".############.",
                ".##..####..##.",
                "+##...##...##+",
                "####......####",
                "#####....#####",
                "#####....#####",
                "####......####",
                "-##...##...##-",
                ".##..####..##.",
                ".############.",
                "..--######--..",
                "....------....",
            ],
            Icon::Finished => &[
                "..............",
                "............++",
                "...........+##",
                "..........+###",
                ".........+###-",
                "++......+###-.",
                "##+....+###-..",
                "###+..+###-...",
                "-###++###-....",
                ".-######-.....",
                "..-####-......",
                "...-##-.......",
                "....--........",
                "..............",
            ],
            Icon::Working => &[
                ".....++++.....",
                ".---.++++.+++.",
                ".---.++++.+++.",
                ".---......+++.",
                "..............",
                "---........###",
                "---........###",
                "---........###",
                "---........###",
                "..............",
                ".---......###.",
                ".---.----.###.",
                ".---.----.###.",
                ".....----.....",
            ],
        }
    }
}

/// Where the grid's lines fall. Blocks are all the same size when a little air at the sides allows it;
/// in between, wider and narrower ones mirror around the middle, so nothing leans.
fn edges(size: u32) -> [u32; GRID + 1] {
    let grid = GRID as u32;
    let whole = size / grid;
    // An odd width cannot mirror around a line, so its last pixel stays air.
    let live = if size - whole * grid <= whole * 2 { whole * grid } else { size - size % 2 };
    let air = (size - live) / 2;
    std::array::from_fn(|ix| {
        let ix = ix as u32;
        let line = |ix: u32| (ix * live * 2 + grid) / (grid * 2);
        air + if ix * 2 <= grid { line(ix) } else { live - line(grid - ix) }
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const SIZES: std::ops::RangeInclusive<u32> = 14..=64;

    fn filled(icon: Icon) -> BTreeSet<(usize, usize)> {
        let rows = icon.art().iter().enumerate();
        rows.flat_map(|(y, row)| row.bytes().enumerate().filter(|one| one.1 != b'.').map(move |(x, _)| (x, y)))
            .collect()
    }

    #[test]
    fn every_picture_fills_its_grid_with_known_letters() {
        for icon in Icon::ALL {
            for row in icon.art() {
                assert_eq!(row.len(), GRID, "{icon:?} {row}");
                assert!(row.bytes().all(|one| one == b'.' || Block::tone(one).is_some()), "{icon:?} {row}");
            }
            assert!(filled(icon).len() >= 20, "{icon:?} is nearly empty");
        }
    }

    #[test]
    fn no_two_icons_share_an_outline() {
        let shapes: BTreeSet<_> = Icon::ALL.into_iter().map(|icon| (filled(icon), icon.art())).collect();
        assert_eq!(shapes.len(), Icon::ALL.len());
        for (ix, a) in Icon::ALL.into_iter().enumerate() {
            for b in &Icon::ALL[ix + 1..] {
                let differ = filled(a).symmetric_difference(&filled(*b)).count();
                assert!(differ >= 6, "{a:?} and {b:?} look alike");
            }
        }
    }

    #[test]
    fn pictures_sit_in_the_middle() {
        for icon in Icon::ALL {
            let cells = filled(icon);
            let sides = |of: fn(&(usize, usize)) -> usize| {
                let (low, high) = (cells.iter().map(of).min().unwrap(), cells.iter().map(of).max().unwrap());
                (low, GRID - 1 - high)
            };
            for (before, after) in [sides(|cell| cell.0), sides(|cell| cell.1)] {
                assert!(before.abs_diff(after) <= 1, "{icon:?} leans: {before} and {after}");
            }
        }
    }

    #[test]
    fn blocks_stay_inside_and_never_overlap() {
        for icon in Icon::ALL {
            for size in SIZES {
                let mut seen = vec![false; (size * size) as usize];
                for block in icon.blocks(size) {
                    assert!(block.x + block.w <= size && block.y + block.h <= size, "{icon:?} at {size}");
                    for y in block.y..block.y + block.h {
                        for x in block.x..block.x + block.w {
                            assert!(!std::mem::replace(&mut seen[(y * size + x) as usize], true), "{icon:?} at {size}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn common_sizes_have_blocks_of_whole_pixels() {
        for (size, step, air) in [(14, 1, 0), (16, 1, 1), (28, 2, 0), (32, 2, 2), (42, 3, 0), (48, 3, 3)] {
            let expected = std::array::from_fn(|ix| air + ix as u32 * step);
            assert_eq!(edges(size), expected, "{size}");
        }
    }

    #[test]
    fn other_sizes_lose_no_block_and_lean_to_no_side() {
        for size in SIZES {
            let edges = edges(size);
            let steps: Vec<_> = edges.windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(steps.iter().all(|step| *step >= 1), "{size}: {steps:?}");
            let widest = steps.iter().max().unwrap() - steps.iter().min().unwrap();
            assert!(widest <= 2, "{size}: {steps:?}");
            assert!(steps.iter().eq(steps.iter().rev()), "{size}: {steps:?}");
        }
    }
}
