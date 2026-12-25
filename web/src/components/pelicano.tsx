const SILUETA =
  "M27.500 13.500C26.500 9.800 23.300 7.500 19.500 7.500 14.500 7.500 11 11.300 11 16c0 6.500 6.500 9.500 6.500 14.500C17.500 36 6 38 4 55c-.1 1 .5 1.500 1.400 1.500H27c8 0 13-5.500 13-12.500C40 37 28 36 26.500 26 29 31 34.500 34 39.500 34 48.500 34 56 29 58.500 22.300c.9.9 1.500 2 1.700 3.300 1.300-2.800.6-5.700-2.200-6.900z"

export function Pelicano({ className }: { className?: string }) {
  return (
    <svg viewBox="3 6.500 58.500 50" className={className} fill="currentColor" overflow="visible" aria-hidden="true">
      <g className="pelicano">
        <path d={SILUETA} />
        <circle className="bulto" r="7" />
      </g>
    </svg>
  )
}
