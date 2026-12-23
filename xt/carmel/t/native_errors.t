# copper: copper's own commands say why a project can't be resolved in one error, with
# who asked for what (copper carmel keeps Carmel's wording; see conflict.t)
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();
my $copper = Copper::XT::copper_bin();

subtest 'conflict between the cpanfile and a dependency' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '< 0.07';\n");
    $app->cmd($copper, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: no version of Try::Tiny satisfies every requirement on it:\n  < 0\.07 +the cpanfile\n  >= 0\.07 +required by Test-Fatal-[\d.]+\n/m;
};

subtest 'no release in range' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '> 99';\n");
    $app->cmd($copper, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: no release of Try::Tiny satisfies > 99 \(the latest is [\d.]+\)$/m;
    unlike $app->stderr, qr/build log|Can't find an artifact/;
};

subtest 'not on CPAN' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'No::Such::Module::Here';\n");
    $app->cmd($copper, "install");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: No::Such::Module::Here isn't on CPAN\n";
};

done_testing;
