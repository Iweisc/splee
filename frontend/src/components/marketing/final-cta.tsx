import { LinkButton } from "@/components/ui/button";
import { ConvergingLines } from "./converging-lines";

export function FinalCta() {
  return (
    <section className="relative mt-40 flex flex-col items-center overflow-hidden px-5">
      <h2 className="text-center text-[clamp(2.5rem,7vw,4rem)] leading-tight font-normal tracking-[-0.02em]">Try it on your own business</h2>
      <LinkButton href="/signup" size="lg" className="relative z-10 mt-8 h-12 rounded-lg px-8">
        Get started
      </LinkButton>
      <ConvergingLines direction="up" className="-mt-6 h-[300px] w-full max-w-[1440px] [mask-image:linear-gradient(#000_55%,transparent)]" />
    </section>
  );
}
