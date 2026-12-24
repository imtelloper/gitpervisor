import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // This app is an independent package nested in the gitpervisor repo.
  // Pin the workspace root so Next doesn't pick the parent repo's lockfile.
  turbopack: { root: __dirname },
  // 85 keeps the small text in the app screenshots readable (the default is 75).
  images: { qualities: [85] },
};

export default nextConfig;
