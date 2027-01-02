import type { Metadata, Viewport } from "next";
import { GeistSans } from "geist/font/sans";
import { GeistMono } from "geist/font/mono";
import "./globals.css";

export const metadata: Metadata = {
  title: "Splee: finds your buyers and writes to each one",
  description:
    "An open-source AI agent that researches your market, finds companies and people who could buy, writes each one an email and drafts answers to the replies.",
  // The manifest is app/manifest.ts. iOS reads this and app/apple-icon.png instead when Splee is added to the home screen.
  appleWebApp: { capable: true, title: "Splee", statusBarStyle: "default" },
};

export const viewport: Viewport = { themeColor: "#f6f5f3" };

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="en" className={`${GeistSans.variable} ${GeistMono.variable} h-full antialiased`}>
      <body className="min-h-full flex flex-col">{children}</body>
    </html>
  );
}
