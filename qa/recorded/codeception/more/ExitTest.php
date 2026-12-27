<?php

namespace Tests\Unit;

class ExitTest extends \Codeception\Test\Unit
{
    public function testBefore(): void
    {
        $this->assertTrue(true);
    }

    public function testLeaves(): void
    {
        echo "leaving\n";
        exit(0);
    }
}
