import { Play } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@/components/ui/dialog"

export function Trailer() {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button variant="outline" size="lg" className="h-14 border-2 border-white !bg-transparent px-6 text-lg font-bold hover:!bg-white hover:text-black">
          <Play className="size-5 fill-current" />
          Ver el tráiler
        </Button>
      </DialogTrigger>
      <DialogContent className="dark w-[min(96vw,160vh)] max-w-none gap-0 border-0 bg-black p-0 text-white sm:max-w-none [&>button]:-top-10 [&>button]:right-0">
        <DialogTitle className="sr-only">Tráiler de PelicanoPDF</DialogTitle>
        <DialogDescription className="sr-only">Cincuenta segundos, con música y un pelícano al final.</DialogDescription>
        <video className="aspect-video w-full" src="./trailer.mp4" poster="./trailer.webp" controls autoPlay playsInline />
      </DialogContent>
    </Dialog>
  )
}
