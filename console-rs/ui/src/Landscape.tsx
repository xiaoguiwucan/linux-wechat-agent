// Layered paths keep the ink landscape crisp on small and high-density screens.
export default function Landscape() {
  const trees = (x: number, y: number, n: number, gap: number, seed: number) =>
    Array.from({ length: n }, (_, i) => {
      const j = (i * 67 + seed * 29) % 31
      const h = 18 + j * 1.55
      return (
        <use
          href="#pine"
          key={i}
          transform={
            'translate(' +
            (x + i * gap) +
            ' ' +
            (y - i * 1.4 + Math.sin(i * 0.51) * 7) +
            ') scale(' +
            h / 75 +
            ')'
          }
        />
      )
    })
  return (
    <svg className="landscape" viewBox="0 0 980 214" preserveAspectRatio="xMaxYMid slice" aria-hidden="true">
      <defs>
        <linearGradient id="sky" x2="1" y2=".4">
          <stop stopColor="#e5f2e6" />
          <stop offset="1" stopColor="#d6ede3" />
        </linearGradient>
        <linearGradient id="lake" x2=".25" y2="1">
          <stop stopColor="#eff6e5" />
          <stop offset="1" stopColor="#a8d5c5" />
        </linearGradient>
        <linearGradient id="mist" x2="1" y2="0">
          <stop offset=".24" stopColor="#e5f2e6" />
          <stop offset=".63" stopColor="#e5f2e6" stopOpacity="0" />
        </linearGradient>
        <linearGradient id="hill" x2="0" y2="1">
          <stop stopColor="#589987" />
          <stop offset="1" stopColor="#a9cfb9" />
        </linearGradient>
        <path
          id="pine"
          d="M0 0v-74l-4 13 2-1-7 13 4-2-8 14 6-2-10 15 9-2-13 16 12-2-13 9h44L9-13l12 3-13-16 9 2L7-39l6 2-8-14 4 2-7-13 2 1-4-13Z"
        />
        <path id="wing" d="M0 0Q7-1 13 5Q16-2 25-4Q16 0 13.5 8Q7 2 0 0" fill="#3c685e" />
        <filter id="paper">
          <feTurbulence baseFrequency=".65" numOctaves="3" stitchTiles="stitch" />
        </filter>
      </defs>
      <path fill="url(#sky)" d="M0 0h980v214H0z" />
      <circle cx="715" cy="73" r="52" fill="#f5efca" opacity=".42" />
      <circle cx="715" cy="73" r="39" fill="#fff2c6" />
      <g stroke="#fff" opacity=".66" strokeLinecap="round">
        <path d="M646 49h37m7 0h21m19 17h68m-97 1h20m-292 9h97m-50-7h68m230 4h65" />
      </g>
      <path
        d="M205 117L349 93 368 94 402 82 445 96 489 62 497 65 521 50 549 71 579 89 606 78 655 99 709 79 756 107 801 69 840 40 876 67 914 39 955 50 980 29V143H205Z"
        fill="#bfdccf"
      />
      <path
        d="M218 147L396 107 422 115 477 87 503 96 551 108 604 95 633 105 680 119 716 108 743 109 809 86 860 58 890 64 929 52 980 23V162Z"
        fill="#98c8b8"
      />
      <path d="M167 108Q296 67 355 109T486 119L572 138 799 143 980 77V214H0Z" fill="url(#lake)" />
      <path d="M274 113Q350 72 400 102T493 121Q512 117 555 134T646 151L338 154Z" fill="url(#hill)" />
      <path d="M673 145Q721 126 751 130T825 102L895 64 930 86 980 58V158Z" fill="#6da998" />
      <path
        d="M390 155h249m88-2h136m-244 12h143m-118 8h30m25 4h47m-197 5h128m-74 8h109m-11 8h89"
        stroke="#fffde7"
        strokeWidth="1.5"
        opacity=".76"
      />
      <path d="M230 107Q365 110 423 138T567 169L452 181 240 159Z" fill="#69a897" />
      <g fill="#428675">
        {trees(851, 181, 22, 7, 1)}
        <path d="M739 165Q793 143 851 141L980 79V183Z" />
      </g>
      <g fill="#246a5c">
        {trees(837, 196, 23, 7, 5)}
        <path d="M763 180Q830 157 898 155T980 127V217H728Z" />
      </g>
      <path d="M0 162Q223 120 370 158T590 214H0Z" fill="#80b29c" />
      <g fill="#164f49">
        {trees(875, 215, 18, 7, 11)}
        <use href="#pine" transform="translate(960 190) scale(1.38)" />
        <use href="#pine" transform="translate(939 196) scale(1.08)" />
        <path d="M703 214Q796 186 878 182T980 146V214Z" />
      </g>
      <g>
        <use href="#wing" transform="translate(590 45) scale(.75)" />
        <use href="#wing" transform="translate(626 59) scale(.52)" />
        <use href="#wing" transform="translate(569 66) scale(.42)" />
      </g>
      <g transform="translate(695 150)" fill="#375b50">
        <path d="M-13 0q17 4 35-1l-5 5H-8Z" />
        <path d="M1 0v-17l9 15Z" fill="#f6f4ce" />
        <path d="M1-19V1" stroke="#375b50" />
      </g>
      <path fill="url(#mist)" d="M0 0h980v214H0z" />
      <path filter="url(#paper)" opacity=".065" d="M0 0h980v214H0z" />
    </svg>
  )
}
