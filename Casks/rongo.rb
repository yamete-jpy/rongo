cask "rongo" do
  version "0.1.10"
  sha256 "a002c3c5227b2d944c58d0b1e6a47ed86a35f97b3806c4a1727a21dca5371d0b"

  url "https://github.com/yamete-jpy/rongo/releases/download/v#{version}/rongo-#{version}-arm64.dmg"
  name "rongo"
  desc "Desktop MongoDB client"
  homepage "https://github.com/yamete-jpy/rongo"

  depends_on arch: :arm64
  depends_on macos: :big_sur

  app "rongo.app"

  zap trash: [
    "~/Library/Application Support/dev.rongo.rongo",
    "~/Library/Application Support/rongo",
  ]

  caveats <<~EOS
    rongo is not notarized by Apple, so macOS blocks its first launch,
    after an update too. Open System Settings > Privacy & Security and
    press Open Anyway, or run:
      xattr -dr com.apple.quarantine /Applications/rongo.app
    To update: brew update && brew upgrade --cask rongo
  EOS
end
