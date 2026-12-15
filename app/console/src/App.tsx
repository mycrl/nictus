import { Route, Routes } from "react-router-dom";

import AgentsPage from "./pages/Agents";
import StreamPage from "./pages/Stream";

export default function App() {
    return (
        <Routes>
            <Route path='/' element={<AgentsPage />} />
            <Route path='/stream' element={<StreamPage />} />
        </Routes>
    );
}
