# NixOS module of the glue session: `programs.glue.enable` sets up what the
# session needs from the system (session entry, PAM services of the lock
# screen, polkit, portals). Takes the flake itself, for the default package.
self:
{ config, lib, pkgs, ... }:
let
  cfg = config.programs.glue;
in
{
  options.programs.glue = {
    enable = lib.mkEnableOption "the glue session (window manager, panel, lock screen)";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "glue.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The glue package to install and register as a session.";
    };

    securityKeyUnlock = lib.mkEnableOption ''
      unlocking the lock screen with a touch of a security key. Adds the
      `glue-lock-key` PAM service (key only, no password module); pam_u2f
      itself is set up with {option}`security.pam.u2f`, with `cue` for the
      hint on the lock screen
    '';

    screenSharing = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether to enable xdg-desktop-portal-wlr, which screen sharing (OBS,
        browsers) goes through, sharing the first monitor without asking.
        Its settings are defaults: set
        {option}`xdg.portal.wlr.settings.screencast` to use a picker.
      '';
    };

    monitorBrightness = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Whether to set up what the settings window needs to change the
        brightness of monitors over DDC/CI: ddcutil, the i2c-dev kernel
        module, and ddcutil's udev rule, which opens the i2c buses of the
        graphics cards to whoever is logged in at the seat.
      '';
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      # playerctl, brightnessctl: the default media and brightness key
      # bindings run them (and the brightness slider of glue-settings).
      environment.systemPackages = [ cfg.package pkgs.playerctl pkgs.brightnessctl ];
      services.displayManager.sessionPackages = [ cfg.package ];
      # glue-session.target, which brings up graphical-session.target (the
      # portal service and other session services only start with it).
      systemd.packages = [ cfg.package ];
      # glue-lock needs a PAM service to check the password.
      security.pam.services.glue-lock = { };
      # The panel's password prompts need the polkit daemon and its helper.
      security.polkit.enable = lib.mkDefault true;

      # Portal backends of the session (glue-portals.conf), wallet included;
      # the GTK backend is the one that file names as the default.
      xdg.portal = {
        enable = true;
        configPackages = [ cfg.package ];
        extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
      };
    }

    (lib.mkIf cfg.securityKeyUnlock {
      security.pam.services.glue-lock-key = {
        u2f.enable = true;
        unixAuth = false;
      };
    })

    (lib.mkIf cfg.monitorBrightness {
      # glue-settings runs ddcutil for the brightness of a monitor.
      environment.systemPackages = [ pkgs.ddcutil ];
      # /dev/i2c-*, which the monitors are asked over.
      boot.kernelModules = [ "i2c-dev" ];
      # 60-ddcutil-i2c.rules: uaccess on the i2c buses of the graphics cards.
      services.udev.packages = [ pkgs.ddcutil ];
    })

    (lib.mkIf cfg.screenSharing {
      xdg.portal.wlr.enable = lib.mkDefault true;
      # The portal asks which monitor to share with a picker (slurp, wofi,
      # rofi, ...) and shares nothing when none is in its PATH; "none"
      # shares the first monitor without asking.
      xdg.portal.wlr.settings.screencast.chooser_type = lib.mkDefault "none";
    })
  ]);
}
