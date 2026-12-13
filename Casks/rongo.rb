cask "rongo" do
  version "0.1.11"
  sha256 "956723a9dac06abda27d635105c46d38d234da7352282da5ba53606e9e443d45"

  url "https://github.com/yamete-jpy/rongo/releases/download/v#{version}/rongo-#{version}-arm64.dmg"
  name "rongo"
  desc "Desktop MongoDB client"
  homepage "https://github.com/yamete-jpy/rongo"

  # rongo updates itself (Update and Restart): `brew upgrade` upgrades it only
  # while the app's own version is older, never over one rongo put in place.
  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :big_sur

  app "rongo.app"

  zap trash: [
    "~/Library/Application Support/dev.rongo.rongo",
    "~/Library/Application Support/rongo",
    "~/Library/Caches/dev.rongo.rongo",
  ]

  caveats <<~EOS
    rongo is not notarized by Apple, so macOS blocks its first launch,
    and the first launch after a brew upgrade. Open System Settings >
    Privacy & Security and press Open Anyway, or run:
      xattr -dr com.apple.quarantine /Applications/rongo.app
    To update, press Update and Restart when rongo says a new version is
    out (or Settings > Check for Updates): that needs no Open Anyway.
  EOS
end
