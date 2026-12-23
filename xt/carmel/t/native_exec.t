# bead: native exec uses .bead/env.json and Bead::Isolate (site_perl off @INC), not
# Carmel's .carmel/MySetup.pm; bead carmel keeps Carmel's runtime.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");

$app->cmd($bead, "exec", "--", "perl", "-e1");
isnt $app->exit_code, 0;
like $app->stderr, qr/run `bead install` first/;

$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;
ok $app->dir->child('.bead/env.json')->exists, ".bead/env.json";
ok !$app->dir->child('.carmel')->exists, "no .carmel/";

$app->cmd($bead, "exec", "--", "perl", "-MTry::Tiny", "-e", 'print $INC{"Try/Tiny.pm"}, "\n"; print grep(/site_perl/, @INC) ? "site\n" : "isolated\n"; print $INC{"Bead/Isolate.pm"} ? "hook\n" : "nohook\n"');
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{/blib/lib/Try/Tiny\.pm$}m, "loads from the store";
like $app->stdout, qr/^isolated$/m, "site_perl is off \@INC";
like $app->stdout, qr/^hook$/m;

$app->cmd($bead, "exec", "--", "perl", "-e", 'print eval { require Carmel::Setup; 1 } ? "carmel\n" : "no carmel\n"');
like $app->stdout, qr/^no carmel$/m, "Carmel's runtime isn't on \@INC under bead exec";

$app->cmd($bead, "run", "perl", "-e1");
isnt $app->exit_code, 0, "no native run: bead exec does it";

# bead carmel install: Carmel's runtime, as before
my $carmel = cli();
$carmel->write_cpanfile("requires 'Try::Tiny';\n");
$carmel->run_ok("install");
ok $carmel->dir->child('.carmel/MySetup.pm')->exists, "bead carmel writes .carmel/MySetup.pm";
$carmel->run_ok("exec", "perl", "-e", 'print $INC{"Carmel/Setup.pm"} ? "carmel\n" : "none\n"');
like $carmel->stdout, qr/^carmel$/m;

done_testing;
