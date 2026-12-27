<?php

declare(strict_types=1);

namespace Tests;

class FunctionalTester extends \Codeception\Actor
{
    use _generated\FunctionalTesterActions;

    private $total = 0;

    /**
     * @Given I start with :n
     */
    public function iStartWith($n)
    {
        $this->total = (int) $n;
    }

    /**
     * @When I add :n
     */
    public function iAdd($n)
    {
        $this->total += (int) $n;
    }

    /**
     * @Then I have :n
     */
    public function iHave($n)
    {
        $this->assertEquals((int) $n, $this->total);
    }
}
