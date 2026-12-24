cask "rongo" do
  version "0.1.12"
  sha256 "fe5076f5f0ceb9843afc8f404d6ff3025357174284be97d3ffacb201860ce402"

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
