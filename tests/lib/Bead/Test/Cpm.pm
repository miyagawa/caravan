package Bead::Test::Cpm;
# Port of cpm's tests/lib/CLI.pm: cpm_install, with_same_local, with_same_home.
# Runs `bead cpm install ...` or the real cpm depending on BEAD_TEST_IMPL.
#
# Logs don't have to match cpm's, so tests use the helpers below to ask what happened
# instead of matching cpm's "Dist-1.0| Successfully installed distribution" lines (bead's
# answers come from its JSON events, BEAD_EVENTS=json:FILE):
#   $r->installed          list of distvnames installed by that run
#   $r->installed_like(qr) the first installed distvname matching qr (or undef)
use v5.24;
use warnings;
use experimental qw(signatures);

use Capture::Tiny 'capture';
use Exporter 'import';
use File::Temp 'tempdir';
use JSON::PP ();
use Bead::Test;

our @EXPORT = qw(cpm_install with_same_local with_same_home);

my $TEMPDIR = tempdir CLEANUP => !$ENV{NO_CLEANUP};

package Bead::Test::Cpm::Result {
    no strict 'refs';
    sub new ($class, %argv) { bless \%argv, $class }
    for my $attr (qw(local out err exit home logfile events)) {
        *$attr = sub ($self) { $self->{$attr} };
    }
    sub log ($self) {
        return $self->{_log} if defined $self->{_log};
        return $self->{_log} = Bead::Test::last_run_log($self->home) if Bead::Test::is_bead();
        open my $fh, "<", $self->logfile or return $self->{_log} = '';
        $self->{_log} = do { local $/; <$fh> };
    }
    sub installed ($self) {
        my $log = $self->log;
        if (Bead::Test::is_bead()) {
            # the dists built, or taken prebuilt from the artifact repository
            open my $fh, "<", $self->events or return;
            return map { $_->{dist} } grep { $_->{event} eq 'finished' && $_->{how} ne 'tested' } map { JSON::PP::decode_json($_) } <$fh>;
        }
        return $log =~ /^\d+ \d+ +(?:DONE|INFO)? *install +\(?\S*\)? *(\S+)\|? *Successfully installed distribution/mg,
               $log =~ /(\S+)\| Successfully installed distribution/mg;
    }
    sub installed_like ($self, $re) {
        (grep { $_ =~ $re } $self->installed)[0];
    }
}

our ($_LOCAL, $_HOME);

# no signature: a prototype before one is 5.28 syntax, and the suite runs on 5.24
sub with_same_local :prototype(&) {
    my($sub) = @_;
    local $_LOCAL = tempdir DIR => $TEMPDIR;
    $sub->();
}

sub with_same_home :prototype(&) {
    my($sub) = @_;
    local $_HOME = tempdir DIR => $TEMPDIR;
    $sub->();
}

sub cpm_install (@argv) {
    my $local = $_LOCAL || tempdir DIR => $TEMPDIR;
    my $home  = $_HOME  || tempdir DIR => $TEMPDIR;
    my $events = (tempdir DIR => $TEMPDIR) . "/events.jsonl";
    my @cmd = Bead::Test::tool_cmd('cpm');
    my ($out, $err, $exit) = capture {
        local %ENV = %ENV;
        delete $ENV{$_} for grep /^PERL_CPM_/, keys %ENV;
        $ENV{PERL5LIB} = Bead::Test::clean_perl5lib();
        $ENV{BEAD_HOME} = $home;
        $ENV{BEAD_EVENTS} = "json:$events";
        $ENV{BEAD_CACHE_DIR} ||= Bead::Test::state_dir("cache");
        # bead's cpm alias takes no --home: BEAD_HOME is the home
        system @cmd, "install", "-L", $local, (Bead::Test::is_bead() ? () : ("--home", $home)), @argv;
    };
    my $logfile = "$home/build.log";
    Bead::Test::Cpm::Result->new(home => $home, local => $local, out => $out, err => $err, exit => $exit, logfile => $logfile, events => $events);
}

1;
