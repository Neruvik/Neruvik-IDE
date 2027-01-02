<?php

namespace Tests\Unit;

class FatalTest extends \Codeception\Test\Unit
{
    public function testMemory(): void
    {
        ini_set('memory_limit', '32M');
        str_repeat('a', 64 * 1024 * 1024);
    }
}
