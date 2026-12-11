{
  description = "Development environments for Clipy Local";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  outputs =
    { nixpkgs, ... }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forSystem =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          isLinux = pkgs.stdenv.hostPlatform.isLinux;
          # Clipy's Linux staging script pins the x64 sherpa-onnx archive.
          hasDesktop = system == "x86_64-linux";

          # Match the FFmpeg ABI used by Linux CI. The full build includes
          # x11grab, PulseAudio and libx264 for the live capture tests.
          ffmpeg = if isLinux then pkgs.ffmpeg_6-full else pkgs.ffmpeg_6;
          python =
            if isLinux then
              # The virtual display tests also run Python with only PATH and
              # the display credentials. Make the ctypes libraries available
              # even in those child processes.
              pkgs.runCommand "clipy-capture-python"
                {
                  nativeBuildInputs = [ pkgs.makeWrapper ];
                }
                ''
                  mkdir -p "$out/bin"
                  makeWrapper ${lib.getExe pkgs.python3} "$out/bin/python3" \
                    --prefix LD_LIBRARY_PATH : "${
                      lib.makeLibraryPath [
                        pkgs.libx11
                        pkgs.libxtst
                      ]
                    }"
                  ln -s python3 "$out/bin/python"
                ''
            else
              pkgs.python3;
          tools =
            with pkgs;
            [
              nodejs_24
              corepack_24
              cargo
              rustc
              rustfmt
              clippy
              git
              python
              ffmpeg
            ]
            ++ lib.optionals isLinux [
              xorg-server
              xauth
              xdpyinfo
              xhost
              xprop
              xrandr
              xwininfo
              pulseaudio
            ];

          desktopTools = with pkgs; [
            pkg-config
            rustPlatform.bindgenHook
            bzip2
            file
            dbus
            openbox
            xterm
            xclock
            xsetroot
            xdotool
          ];
          desktopLibraries =
            with pkgs;
            [
              alsa-lib
              ffmpeg
              glib-networking
              gsettings-desktop-schemas
              gtk3
              libayatana-appindicator
              librsvg
              libx11
              libxcb
              libxfixes
              libxi
              libxrandr
              libxtst
              openssl
              pipewire
              webkitgtk_4_1
            ]
            ++ (with pkgs.gst_all_1; [
              gstreamer
              gst-plugins-base
              gst-plugins-good
              gst-libav
            ]);

          packageShell = pkgs.mkShell {
            name = "clipy-packages";
            packages = tools;
            # Corepack reads the packageManager field in each pnpm project.
            COREPACK_ENABLE_DOWNLOAD_PROMPT = "0";
          };
          desktopShell = pkgs.mkShell {
            name = "clipy-desktop";
            inputsFrom = [ packageShell ];
            nativeBuildInputs = desktopTools;
            buildInputs = desktopLibraries;
            inherit (packageShell) COREPACK_ENABLE_DOWNLOAD_PROMPT;
            shellHook = ''
              # Tauri loads the tray library at runtime. GTK and GIO also need
              # their schemas and TLS modules when running the unwrapped binary.
              export LD_LIBRARY_PATH="${
                lib.makeLibraryPath [ pkgs.libayatana-appindicator ]
              }''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              export XDG_DATA_DIRS="''${GSETTINGS_SCHEMAS_PATH:+$GSETTINGS_SCHEMAS_PATH:}''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
              export GIO_EXTRA_MODULES="${lib.getLib pkgs.glib-networking}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
            '';
          };
        in
        {
          devShells = {
            default = if hasDesktop then desktopShell else packageShell;
            packages = packageShell;
          }
          // lib.optionalAttrs hasDesktop { desktop = desktopShell; };

          checks = {
            development-tools =
              pkgs.runCommand "clipy-development-tools"
                {
                  nativeBuildInputs = tools;
                }
                ''
                  node --version
                  command -v pnpm
                  cargo --version
                  rustfmt --version
                  cargo clippy --version
                  ffmpeg -hide_banner -encoders > encoders
                  grep -w libx264 encoders
                  ${lib.optionalString isLinux ''
                    command -v Xvfb
                    env -i PATH="$PATH" python3 -c 'import ctypes; ctypes.CDLL("libX11.so.6"); ctypes.CDLL("libXtst.so.6")'
                    ffmpeg -hide_banner -demuxers > demuxers
                    grep -w x11grab demuxers
                    grep -w pulse demuxers
                  ''}
                  touch "$out"
                '';
          }
          // lib.optionalAttrs hasDesktop {
            desktop-dependencies =
              pkgs.runCommand "clipy-desktop-dependencies"
                {
                  nativeBuildInputs = desktopTools;
                  buildInputs = desktopLibraries;
                }
                ''
                  pkg-config --print-errors --exists \
                    webkit2gtk-4.1 gtk+-3.0 ayatana-appindicator3-0.1 \
                    alsa libpipewire-0.3 openssl x11 xcb xi xtst xrandr xfixes \
                    libavcodec libavdevice libavfilter libavformat libavutil libswresample libswscale
                  test -f "$(pkg-config --variable=includedir libavcodec)/libavcodec/avcodec.h"
                  test -f "$LIBCLANG_PATH/libclang.so"
                  export GST_REGISTRY="$TMPDIR/gstreamer-registry.bin"
                  gst-inspect-1.0 appsink > /dev/null
                  gst-inspect-1.0 avdec_h264 > /dev/null
                  touch "$out"
                '';
          };

          formatter = pkgs.nixfmt;
        };
      perSystem = lib.genAttrs systems forSystem;
    in
    {
      devShells = lib.mapAttrs (_: value: value.devShells) perSystem;
      checks = lib.mapAttrs (_: value: value.checks) perSystem;
      formatter = lib.mapAttrs (_: value: value.formatter) perSystem;
    };
}
