FROM node:22-bookworm-slim AS build
RUN corepack enable
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
# `next build` bakes API_URL in, so the API's container has to be reachable as `api`.
ENV API_URL=http://api:8787 NEXT_OUTPUT=standalone NEXT_TELEMETRY_DISABLED=1
RUN pnpm build

FROM node:22-bookworm-slim
WORKDIR /app
COPY --from=build /app/.next/standalone ./
COPY --from=build /app/.next/static ./.next/static
COPY --from=build /app/public ./public
USER node
ENV NODE_ENV=production PORT=3333 HOSTNAME=0.0.0.0
EXPOSE 3333
CMD ["node", "server.js"]
