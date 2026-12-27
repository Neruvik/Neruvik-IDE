Feature: Sums
  Scenario: Adding two numbers
    Given I start with 1
    When I add 2
    Then I have 3

  Scenario: A wrong :: sum / here
    Given I start with 1
    When I add 2
    Then I have 4

  Scenario Outline: Adding more
    Given I start with <a>
    When I add <b>
    Then I have <c>

    Examples:
      | a | b | c |
      | 1 | 1 | 2 |
      | 2 | 2 | 5 |
