# bead: an error that suggests a command names the one the user ran: bead for bead's own
# commands, carmel under the carmel front end (PER-164)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

subtest 'remove with no modules' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "remove");
    is $app->exit_code, 2, "a usage error";
    is $app->stderr, "error: the following required arguments were not provided:\n  <MODULE>...\n\nUsage: bead remove [OPTIONS] <MODULE>...\n\nFor more information, try '--help'.\n";
};

subtest "the front end's help names it" => sub {
    my $app = cli();
    for my $cmd (qw(update install)) {
        $app->cmd($bead, "carmel", $cmd, "--help");
        is $app->exit_code, 1, "carmel $cmd --help is carmel help, which exits 1";
        like $app->stdout, qr/^Usage: carmel <command>$/m, "carmel $cmd --help";
        like $app->stdout, qr{perldoc Carmel, or\nhttps://metacpan.org/pod/Carmel}, "and points to Carmel's documentation";
        unlike $app->stdout, qr/\bbead (add|install|update)\b/, "no bead command in it";
    }
};

subtest 'a lock the artifact disagrees with' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    my $lock = $app->dir->child('cpanfile.snapshot.sha256');
    my $good = $lock->slurp;
    (my $bad = $good) =~ s/^([0-9a-f])/$1 eq '0' ? '1' : '0'/e;
    $lock->spew($bad);
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/was built from an archive with sha256 .* Check where the archive came from; if \S*cpanfile\.snapshot\.sha256 changed by mistake, restore it from version control$/m or diag $app->stderr;
    unlike $app->stderr, qr/carmel/;
    $app->dir->child('.carmel')->remove_tree;
    $app->cmd($bead, "carmel", "install");
    like $app->stderr, qr/`carmel reinstall Try::Tiny` rebuilds it from a fresh download/, "Carmel's reinstall under carmel";
    $lock->spew($good);
};

subtest 'install --frozen with a requirement the snapshot lacks' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
    $app->cmd($bead, "install", "--frozen");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/Class::Tiny/;
    like $app->stderr, qr/`bead install`/ or diag $app->stderr;
    unlike $app->stderr, qr/carmel/;
};

done_testing;
