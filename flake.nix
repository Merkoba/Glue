{
  description = "glue - a fast, opinionated floating window manager for river, with its own panel";

  inputs.nixpkgs.url = "nixpkgs";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});

      buildDeps = pkgs: with pkgs; [
        wayland
        libxkbcommon
        gtk4
        gtk4-layer-shell
        libpulseaudio
        pam
        glib
        pango
        cairo
        gdk-pixbuf
        graphene
      ];
    in
    {
      packages = forAll (pkgs: rec {
        glue = pkgs.rustPlatform.buildRustPackage {
          pname = "glue";
          version = "1.1.0";
          src = pkgs.lib.cleanSource ./.;
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = with pkgs; [ pkg-config wrapGAppsHook4 makeWrapper ];
          buildInputs = buildDeps pkgs;
          postInstall = ''
            install -Dm755 session/glue-session $out/bin/glue-session
            install -Dm644 session/glue.desktop $out/share/wayland-sessions/glue.desktop
            substituteInPlace $out/share/wayland-sessions/glue.desktop \
              --replace-fail "Exec=glue-session" "Exec=$out/bin/glue-session"
            install -Dm644 session/glue-portals.conf -t $out/share/xdg-desktop-portal
            install -Dm644 session/glue-session.target -t $out/lib/systemd/user
            install -Dm644 session/org.glue.Calendar.desktop -t $out/share/applications
            install -Dm644 img/org.glue.Calendar.svg -t $out/share/icons/hicolor/scalable/apps
            install -Dm644 docs/CONFIG.md README.md -t $out/share/doc/glue
          '';
          # The session script needs river; everything else it starts is
          # looked up in the user's PATH.
          postFixup = ''
            wrapProgram $out/bin/glue-session --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.river ]}
          '';
          passthru.providedSessions = [ "glue" ];
          meta = {
            description = "Floating window manager for river with manual snapping, plus a dark panel";
            license = pkgs.lib.licenses.gpl3Only;
            platforms = pkgs.lib.platforms.linux;
          };
        };
        default = glue;
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            rustc
            cargo
            clippy
            rustfmt
            rust-analyzer
            pkg-config
            mold
          ];
          buildInputs = buildDeps pkgs;
          packages = with pkgs; [ river grim wlr-randr foot ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          # Link with mold in the dev shell only; linking the GTK panel is a
          # large share of each incremental rebuild.
          RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
        };
      });
    };
}
