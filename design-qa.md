# Comparison with the Sites v4 mockup

Checked in a 1440 × 900 macOS window using the Material theme and the same panel arrangement. The screenshots showed an open PHP file and the search palette.

Neruvik reproduces the mockup layout with an approximately 53 px title bar, a 77 px tool rail, an approximately 337 px agent panel, 42 px tabs, and a 22 px editor line height. It uses Neruvik icons, selection states, and native fonts. The first version covers the command line, real tabs, and the views described in the README. Demo PR/MR and data client views were outside that initial scope.

For the screenshots, the window loaded files from disk, ran `php -l`, and received a Codex response. The palette displayed files found in the open directory. Integration tests used real language servers and Symfony and Vercube projects. Screenshots and test data are not included in the application package.
