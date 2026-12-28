# caravan: an error that suggests a command names caravan's own commands, never a front end's
# (PER-164)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


subtest 'remove with no modules' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run("remove");
    is $app->exit_code, 2, "a usage error";
    is $app->stderr, "error: the following required arguments were not provided:\n  <MODULE>...\n\nUsage: caravan remove [OPTIONS] <MODULE>...\n\nFor more information, try '--help'.\n";
};

subtest 'a lock the artifact disagrees with' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    my $good = $lock->slurp;
    (my $bad = $good) =~ s/^([0-9a-f])/$1 eq '0' ? '1' : '0'/e;
    $lock->spew($bad);
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/was built from an archive with sha256 .* Check where the archive came from; if \S*cpanfile\.snapshot\.sha256 changed by mistake, restore it from version control$/m or diag $app->stderr;
    unlike $app->stderr, qr/carmel/;
    $lock->spew($good);
};

subtest 'install --frozen with a requirement the snapshot lacks' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
    $app->run("install", "--frozen");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Class::Tiny/;
    like $app->stderr, qr/`caravan install`/ or diag $app->stderr;
    unlike $app->stderr, qr/carmel/;
};

done_testing;
