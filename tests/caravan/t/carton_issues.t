# caravan: open Carton issues checked against the main CLI (PER-80). Ported from Carton's
# carton_issues.t. Carton #248 (an install keeps the files it didn't put in local/) is in
# rollout_target.t, and #99 (a git URL as the module name) in errors.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

# Carton #265: Module::Find 0.09's Find.pm has a UTF-8 BOM and CRLF line endings
subtest 'a .pm with a BOM and CRLF' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Module::Find', '== 0.09';\n");
    $app->run_ok("install");
    like snapshot_text($app), qr/^      Module::Find 0\.09$/m, "the snapshot has Module::Find 0.09";
    is $app->snapshot->find('Module::Find')->pathname, 'C/CR/CRENZ/Module-Find-0.09.tar.gz', "... from CRENZ's release";
    # it doesn't compile on perls from 5.22 on (defined(@array)), so check the file
    $app->run_ok("install", "--local");
    my $pm = $app->dir->child("local/lib/perl5/Module/Find.pm")->slurp_raw;
    like $pm, qr/\A\xEF\xBB\xBF/, "local/ has Find.pm with its BOM";
    like $pm, qr/\r\n/, "... and its CRLF line endings";
    $app->run_ok("package");
    ok -f ($app->dir . "/vendor/cache/authors/id/C/CR/CRENZ/Module-Find-0.09.tar.gz"), "packaged";
};

# Carton #274: pinning Mail::Mailer recorded MailTools twice (the pin and the latest)
subtest 'a dist pinned through one of its modules is recorded once' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Mail::Mailer', '== 2.18';\n");
    $app->run_ok("install");
    my @mailtools = snapshot_text($app) =~ /^  (MailTools-\S+)$/mg;
    is_deeply \@mailtools, ['MailTools-2.18'], "one MailTools in the snapshot";
    $app->run_ok("exec", "perl", "-MMail::Mailer", "-e", 'print Mail::Mailer->VERSION');
    is $app->stdout, "2.18", "exec loads Mail::Mailer 2.18";
};

# Carton #105, #292: the verbose option works after the command, but not past the
# command exec runs
subtest 'options after the command' => sub {
    my $app = cli(own_home => 1);
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install", "-v");
    like $app->stderr, qr/^Building Try-Tiny-\S+ \.\.\. OK$/m, "install -v shows each dist's steps";
    $app->run_ok("exec", "--", "perl", "-e", 'print "@ARGV\n"', "--", "--verbose", "-v");
    is $app->stdout, "--verbose -v\n", "exec's command keeps its own";
};

# Carton #243: help install says the dependencies' tests aren't run, and where to run them
subtest 'help' => sub {
    my $app = cli();
    $app->run_ok("help", "install");
    like $app->stdout, qr/caravan\s+install\s+doesn't\s+run\s+dependencies'\s+tests;\s+caravan\s+test-deps\s+runs\s+their\s+suites\./;
};

sub snapshot_text { $_[0]->dir->child('cpanfile.snapshot')->slurp }

done_testing;
