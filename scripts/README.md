# Scripts

## Build and Run

Builds the settings app (`$HOME/gh/_fzs/commandspace-settings`) and a release
CommandSpace, then launches it.

On macOS the release `CommandSpace.app` bundle is created and opened. On Linux
the release binary is launched in the background; a running instance is stopped
first, and output goes to `~/.cache/commandspace/build-and-run.log`.

```sh
./build-and-run.sh
```

## Headless App Screenshot

Runs the app on a headless X server, with a throwaway configuration in a
throwaway home directory, and writes a PNG of the screen. The optional command
is what the first tab runs, which is how GPU rendering (Sixel graphics, for
example) is checked without a desktop session.

```sh
./app-under-xvfb.sh /tmp/app.png
./app-under-xvfb.sh /tmp/chafa.png "chafa ~/image.png -f sixels"
```

Depends on Xvfb, ImageMagick's `import`, and a build of the app; the report
names the image, the configuration, and the log of the run.

## Flamegraph

Run the release version of CommandSpace while recording call stacks. After the
CommandSpace process exits, a flamegraph will be generated and it's URI printed
as the only output to STDOUT.

```sh
./create-flamegraph.sh
```

Running this script depends on an installation of `perf`.

## ANSI Color Tests

We include a few scripts for testing the color of text inside a terminal. The
first shows various foreground and background variants. The second enumerates
all the colors of a standard terminal. The third enumerates the 24-bit colors.

```sh
./fg-bg.sh
./colors.sh
./24-bit-colors.sh
```
